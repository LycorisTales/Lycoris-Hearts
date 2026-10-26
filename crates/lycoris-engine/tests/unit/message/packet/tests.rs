use super::*;

/// The first 32 bytes of ReMiX `186#999/3~0/1` packet 1. Its table offset
/// lands 0x34 bytes into the real packet, so `packet+4` is the `04 20` Position
/// record's first word pair.
const MID_STREAM: [u8; 32] = [
    0x07, 0x10, 0x00, 0x03, 0x04, 0x20, 0x8a, 0xff, 0xbe, 0x00, 0x0e, 0x4e, 0x03, 0x00, 0x01, 0x00,
    0x76, 0x00, 0x00, 0x00, 0x79, 0x00, 0x84, 0x00, 0x7d, 0x00, 0x90, 0x00, 0x18, 0x00, 0x17, 0x00,
];

fn le(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

/// `RmfStart` loops over the count's low byte and puts the stream at
/// `packet + 8 + (count << 2)` in 32 bits; neither refuses the packet.
#[test]
fn a_mid_stream_speaker_word_reads_four_speakers_and_no_stream() -> io::Result<()> {
    let packet = MessagePacket::parse(1, &MID_STREAM, PageStyle::default(), 1 << 10)?;
    assert_eq!(packet.speaker_word, 0xff8a_2004);
    assert_eq!(
        packet.speakers,
        vec![
            SpeakerEntry {
                character: 0x00be,
                variant: 0x4e0e
            },
            SpeakerEntry {
                character: 3,
                variant: 1
            },
            SpeakerEntry {
                character: 0x76,
                variant: 0
            },
            SpeakerEntry {
                character: 0x79,
                variant: 0x84
            },
        ]
    );
    assert_eq!(packet.stream_offset, 0xfe28_8018);
    assert!(packet.tokens.is_empty());
    assert!(packet.empty());
    assert!(matches!(
        packet.diagnostics.as_slice(),
        [MessageDiagnostic::StreamOutsidePacket {
            code: "message.packet.stream_outside",
            packet: 1,
            speaker_word: 0xff8a_2004,
            packet_bytes: 32,
        }]
    ));
    Ok(())
}

/// A table that fits reads exactly as before.
#[test]
fn a_speaker_table_that_fits_is_read_whole() -> io::Result<()> {
    let mut raw = le(&[1, 2, 0x0001_0014, 0x0000_001c]);
    raw.extend([0x0f, 0x25, 0, 0, 1, 0, 0x30, 0, 0, 0]);
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), 1 << 10)?;
    assert_eq!(packet.speaker_word, 2);
    assert_eq!(packet.speakers.len(), 2);
    assert_eq!(packet.stream_offset, 16);
    assert_eq!(packet.pages.len(), 1);
    assert!(packet.diagnostics.is_empty());
    Ok(())
}

/// The sum wraps: a word of `0xFFFF_FFFE` points the stream at the packet's
/// own first byte, and the walk starts there.
#[test]
fn a_wrapping_speaker_word_walks_from_the_packet_start() -> io::Result<()> {
    let raw = le(&[0, 0xffff_fffe]);
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), 1 << 10)?;
    assert_eq!(packet.stream_offset, 0);
    assert_eq!(packet.tokens.first().map(|token| token.offset), Some(0));
    assert!(packet.tokens.first().is_some_and(Token::is_end));
    assert!(packet.diagnostics.is_empty());
    Ok(())
}
