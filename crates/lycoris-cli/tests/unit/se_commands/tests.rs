use super::*;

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
