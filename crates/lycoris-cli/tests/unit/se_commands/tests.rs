use super::*;

#[test]
fn service_wav_sink_preserves_samples_and_refuses_incomplete_or_stale_output() -> io::Result<()> {
    use lycoris_audio::playback_service::BlockSink;
    let mut sink = ServiceWavSink::new(Vec::new(), 2)?;
    assert!(sink.submit(2, &[[1, 2]]).is_err());
    assert_eq!(sink.writer.len(), 44);
    let submitted = sink.submit(1, &[[i16::MIN, i16::MAX]])?;
    assert_eq!(submitted.timeline_frames, 1);
    assert_eq!(submitted.device_frames, 0);
    assert!(sink.finish().is_err());
    sink.submit(1, &[[1234, -5678]])?;
    assert!(sink.finish()?);
    assert!(sink.drained()?);
    assert_eq!(sink.writer.len(), 52);
    assert_eq!(&sink.writer[..44], &wav_header(2)?);
    let expected: Vec<u8> = [i16::MIN, i16::MAX, 1234, -5678]
        .into_iter()
        .flat_map(i16::to_le_bytes)
        .collect();
    assert_eq!(&sink.writer[44..], expected);
    assert!(sink.submit(1, &[[0, 0]]).is_err());
    assert_eq!(sink.totals().callbacks, 0);
    Ok(())
}

#[test]
fn service_wav_export_uses_every_tick_without_a_device() -> io::Result<()> {
    use lycoris_audio::playback_service::{
        AudioAssets, AudioPlaybackService, ServiceConfig, TickAudioRequests,
    };
    use std::sync::{Arc, Mutex};
    #[derive(Clone, Default)]
    struct Buffer(Arc<Mutex<Vec<u8>>>);
    impl Write for Buffer {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0
                .lock()
                .map_err(|_| io::Error::other("test buffer lock poisoned"))?
                .extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let buffer = Buffer::default();
    let sink = ServiceWavSink::new(buffer.clone(), 7 * SERVICE_BLOCK_FRAMES)?;
    let stream = TraceRequestStream {
        batches: (0..7)
            .map(|tick| TickAudioRequests::empty(tick, 1))
            .collect(),
        next: 0,
        started: None,
        released_generation: 1,
        gate: Arc::new(SeekGate::default()),
        free_running: true,
    };
    let report = AudioPlaybackService::start(
        ServiceConfig::default(),
        AudioAssets::default(),
        stream,
        sink,
    )?
    .join()?;
    assert_eq!(report.final_positions.tick, 7);
    assert_eq!(report.queued_timeline_frames, 5_600);
    assert_eq!(report.diagnostics.blocks_submitted, 7);
    assert_eq!(report.totals.callbacks, 0);
    assert_eq!(report.totals.output_frames, 0);
    let bytes = buffer
        .0
        .lock()
        .map_err(|_| io::Error::other("test buffer lock poisoned"))?;
    assert_eq!(bytes.len(), 44 + 5_600 * 4);
    assert!(bytes[44..].iter().all(|byte| *byte == 0));
    Ok(())
}

#[test]
fn bank_specs_parse_and_name_their_slots() -> io::Result<()> {
    assert_eq!(BankSpec::parse("keep")?.slot(), 0);
    assert_eq!(BankSpec::parse("map:6")?, BankSpec::Map(6));
    assert_eq!(BankSpec::parse("map:6")?.slot(), 8);
    assert_eq!(
        BankSpec::parse("kind:5/757020")?,
        BankSpec::Kind {
            kind: 5,
            alias: 757020
        }
    );
    assert_eq!(BankSpec::parse("kind:5/757020")?.slot(), 9);
    assert!(BankSpec::parse("kind:5").is_err());
    assert!(BankSpec::parse("map:x").is_err());
    assert!(BankSpec::parse("").is_err());
    Ok(())
}

#[test]
fn play_se_operands_unpack_as_command_75_does() -> io::Result<()> {
    let command = TraceCommand {
        tick: 17,
        order: 0,
        opcode: 0x75,
        argument: 0,
        operands: vec![2_686_976, 169, 80, 64],
        name: "play_sound_effect".into(),
    };
    let request = decode_play_se(&command)?;
    assert_eq!(request.bank, 9);
    assert_eq!(request.id, 169);
    assert_eq!(request.params.p6, 80);
    assert_eq!(request.params.p7, 0x40);
    assert_eq!(request.params.p8, 0);

    assert_eq!(request.packed, 0x9000_0000);
    assert!(!request.positional);

    // A negative bank is the signed five-bit form: 0x1D is -3, the speaking
    // character's own bank.
    let command = TraceCommand {
        operands: vec![0x001d_0000, 1, 0, 0x40],
        ..command
    };
    assert_eq!(decode_play_se(&command)?.bank, -3);
    Ok(())
}

#[test]
fn stop_se_class_four_matches_the_class_four_plays_the_trace_makes() -> io::Result<()> {
    let command = TraceCommand {
        tick: 16,
        order: 0,
        opcode: 0x76,
        argument: 64,
        operands: vec![0],
        name: "stop_sound_effect".into(),
    };
    assert_eq!(decode_stop_se(&command), (0x4000_0000, 0x7000_0000, 0));
    // 757/2's bank-8 plays carry word 0 bits 21..23 = 4 and its bank-9
    // plays carry 1, so this stop takes the first group and leaves the
    // second sounding.
    let play = TraceCommand {
        tick: 16,
        order: 1,
        opcode: 0x75,
        argument: 0,
        operands: vec![0x0088_0000, 220, 0x20, 0x40],
        name: "play_sound_effect".into(),
    };
    let bank8 = decode_play_se(&play)?;
    assert_eq!(bank8.bank, 8);
    assert_eq!(bank8.packed & 0x7000_0000, 0x4000_0000);
    let play = TraceCommand {
        operands: vec![0x0029_0000, 169, 0x50, 0x40],
        ..play
    };
    let bank9 = decode_play_se(&play)?;
    assert_eq!(bank9.bank, 9);
    assert_eq!(bank9.packed & 0x7000_0000, 0x1000_0000);
    Ok(())
}

#[test]
fn stop_se_class_fifteen_is_fadeout_all_and_stops_under_a_zero_mask() -> io::Result<()> {
    let command = TraceCommand {
        tick: 0,
        order: 0,
        opcode: 0x76,
        argument: 0xf0,
        operands: vec![45],
        name: "stop_sound_effect".into(),
    };

    assert_eq!(decode_stop_se(&command), (0, 0, 45));
    Ok(())
}

#[test]
fn the_wav_header_is_stereo_48k_16bit() -> io::Result<()> {
    let header = wav_header(240_000)?;
    assert_eq!(&header[0..4], b"RIFF");
    assert_eq!(&header[8..12], b"WAVE");
    assert_eq!(u16::from_le_bytes([header[22], header[23]]), 2);
    assert_eq!(
        u32::from_le_bytes([header[24], header[25], header[26], header[27]]),
        48_000
    );
    assert_eq!(
        u32::from_le_bytes([header[40], header[41], header[42], header[43]]),
        960_000
    );
    Ok(())
}
