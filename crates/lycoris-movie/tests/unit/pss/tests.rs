use super::*;

fn timestamp(prefix: u8, value: u64) -> [u8; 5] {
    [
        (prefix << 4) | (((value >> 30) as u8 & 7) << 1) | 1,
        (value >> 22) as u8,
        (((value >> 15) as u8 & 0x7F) << 1) | 1,
        (value >> 7) as u8,
        ((value as u8 & 0x7F) << 1) | 1,
    ]
}

fn pes(stream_id: u8, pts: u64, dts: Option<u64>, payload: &[u8]) -> Vec<u8> {
    let mut optional = Vec::new();
    let flags = if let Some(dts) = dts {
        optional.extend_from_slice(&timestamp(3, pts));
        optional.extend_from_slice(&timestamp(1, dts));
        0xC0
    } else {
        optional.extend_from_slice(&timestamp(2, pts));
        0x80
    };
    let pes_len = 3 + optional.len() + payload.len();
    assert!(pes_len <= usize::from(u16::MAX));
    let mut out = vec![0, 0, 1, stream_id];
    out.extend_from_slice(&(pes_len as u16).to_be_bytes());
    out.extend_from_slice(&[0x80, flags, optional.len() as u8]);
    out.extend_from_slice(&optional);
    out.extend_from_slice(payload);
    out
}

fn fixture() -> Vec<u8> {
    let mut stream = vec![0, 0, 1, 0xBA, 0x44, 0, 4, 0, 4, 1, 1, 0x27, 3, 0xF8];
    stream.extend_from_slice(&pes(0xE0, 300, Some(200), &[0xAA, 0, 0]));
    stream.extend_from_slice(&pes(
        0xE0,
        100,
        Some(90),
        &[1, 0xB3, 0x28, 0x01, 0xC0, 0x25, 0xBB],
    ));
    stream.extend_from_slice(&pes(0xBD, 310, None, &[0xFF, 0x90, 0, 0, 1, 2]));
    stream.extend_from_slice(&pes(0xBD, 320, None, &[0xFF, 0x90, 0, 0, 3, 4]));
    stream.extend_from_slice(&pes(0xBD, 330, None, &[0xFF, 0x90, 0, 1, 5, 6]));
    let remaining = SECTOR_BYTES - stream.len();
    assert!(remaining >= 6);
    stream.extend_from_slice(&[0, 0, 1, 0xBE]);
    stream.extend_from_slice(&((remaining - 6) as u16).to_be_bytes());
    stream.resize(SECTOR_BYTES, 0);
    stream.extend_from_slice(&[0, 0, 1, PROGRAM_END_CODE]);
    stream.resize(SECTOR_BYTES * 2, 0);
    stream
}

#[test]
fn incremental_demux_retains_timing_and_sequence_metadata() -> Result<(), DemuxError> {
    let source = fixture();
    let mut demux = PssDemuxer::default();
    let mut events = Vec::new();
    let split_pattern = [1_usize, 2, 7, 3, 31, 5, 409];
    let mut offset = 0;
    let mut split = 0;
    while offset < source.len() {
        let length = split_pattern[split % split_pattern.len()].min(source.len() - offset);
        events.extend(demux.push(&source[offset..offset + length])?);
        offset += length;
        split += 1;
    }
    demux.finish()?;

    let videos: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            DemuxEvent::Video(packet) => Some(packet),
            _ => None,
        })
        .collect();
    assert_eq!(videos.len(), 2);
    assert_eq!(videos[0].timing.pts, Some(Timestamp90Khz(300)));
    assert_eq!(videos[0].timing.dts, Some(Timestamp90Khz(200)));
    assert_eq!(videos[1].timing.pts, Some(Timestamp90Khz(100)));
    assert_eq!(videos[1].timing.dts, Some(Timestamp90Khz(90)));
    assert_eq!(
        demux.sequence_header(),
        Some(Mpeg2SequenceHeader {
            width: 640,
            height: 448,
            aspect_ratio_code: 2,
            frame_rate_code: 5,
            frame_rate: FrameRate {
                numerator: 30,
                denominator: 1
            }
        })
    );
    assert!(matches!(events.last(), Some(DemuxEvent::ProgramEnd { .. })));
    Ok(())
}

#[test]
fn every_private_pes_loses_its_own_typed_selector() -> Result<(), DemuxError> {
    let mut demux = PssDemuxer::default();
    let events = demux.push(&fixture())?;
    let audio: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            DemuxEvent::Audio(packet) => Some(packet),
            _ => None,
        })
        .collect();
    assert_eq!(audio.len(), 3);
    assert!(matches!(audio[0], AudioPacket::Pcm { data, .. } if data == &[1, 2]));
    assert!(matches!(audio[1], AudioPacket::Pcm { data, .. } if data == &[3, 4]));
    assert!(matches!(audio[2], AudioPacket::Sac { data, .. } if data == &[5, 6]));
    Ok(())
}

#[test]
fn program_end_requires_a_complete_aligned_sector() -> Result<(), DemuxError> {
    let source = fixture();
    let mut demux = PssDemuxer::default();
    let events = demux.push(&source[..SECTOR_BYTES + 4])?;
    assert!(!demux.has_program_end());
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, DemuxEvent::ProgramEnd { .. }))
    );
    assert!(matches!(
        demux.finish(),
        Err(DemuxError::UnexpectedEof { .. })
    ));
    let events = demux.push(&source[SECTOR_BYTES + 4..])?;
    assert!(matches!(
        events.as_slice(),
        [DemuxEvent::ProgramEnd { file_offset: 0x800 }]
    ));
    demux.finish()
}

#[test]
fn malformed_and_oversized_packets_are_rejected() {
    let limits = DemuxLimits {
        max_packet_bytes: 32,
        ..DemuxLimits::default()
    };
    let mut demux = PssDemuxer::new(limits);
    assert!(matches!(
        demux.push(&[0, 0, 1, 0xE0, 0, 40]),
        Err(DemuxError::PacketLimit { .. })
    ));

    let mut demux = PssDemuxer::default();
    let unknown = pes(0xBD, 0, None, &[0xFF, 0x90, 0, 2]);
    assert!(matches!(
        demux.push(&unknown),
        Err(DemuxError::Malformed {
            message: "unknown private audio selector",
            ..
        })
    ));
}
