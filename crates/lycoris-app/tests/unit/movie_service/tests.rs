use super::*;
use lycoris_formats::revision::SourceRevision;
use std::{
    error::Error,
    time::{Duration, Instant},
};

#[test]
fn movie_sac_prepares_tables_once_and_pcm_does_not_request_them() -> Result<(), Box<dyn Error>> {
    use lycoris_formats::sac::{idct, pass1, pass3};
    struct TablesFactory {
        tables: Arc<decoder::Tables>,
        loads: AtomicU64,
    }
    impl MovieSourceFactory for TablesFactory {
        fn open(&self) -> io::Result<Box<dyn AssetSource>> {
            Err(io::Error::other("unused synthetic source"))
        }
        fn label(&self) -> String {
            "synthetic audio".to_owned()
        }
        fn sac_tables(&self) -> io::Result<Arc<decoder::Tables>> {
            self.loads.fetch_add(1, Ordering::Relaxed);
            Ok(Arc::clone(&self.tables))
        }
    }
    let factory = TablesFactory {
        tables: Arc::new(decoder::Tables {
            pass1: pass1::Tables {
                transform: [[0; 4]; 16],
                lookup: [[0; 2]; 512],
            },
            idct: idct::Tables {
                vectors: [[0; 4]; 256],
            },
            pass3: pass3::Tables {
                window: [[0; 4]; 128],
                synthesis: [[0; 4]; 8],
            },
        }),
        loads: AtomicU64::new(0),
    };
    let cancel = AtomicBool::new(false);
    let paused = AtomicBool::new(false);
    let shared = SharedProgress::new();
    let (sender, _receiver) = tracked_channel(2);
    let mut pcm = MovieAudioDecoder::new(1, None, sender)?;
    pcm.push(
        AudioPacket::Pcm {
            file_offset: 0,
            timing: Default::default(),
            data: Vec::new(),
        },
        &cancel,
        &paused,
        &shared,
        &factory,
    )?;
    assert_eq!(factory.loads.load(Ordering::Relaxed), 0);
    let (sender, _receiver) = tracked_channel(2);
    let mut sac = MovieAudioDecoder::new(2, None, sender)?;
    for _ in 0..3 {
        // A partial header keeps the decoder waiting without requiring game data.
        sac.push(
            AudioPacket::Sac {
                file_offset: 0,
                timing: Default::default(),
                data: Vec::new(),
            },
            &cancel,
            &paused,
            &shared,
            &factory,
        )?;
    }
    assert_eq!(factory.loads.load(Ordering::Relaxed), 1);
    let MovieAudioDecoder::Sac { decoder, .. } = sac else {
        return Err("SAC decoder was not selected".into());
    };
    assert!(Arc::ptr_eq(&decoder.tables, &factory.tables));
    Ok(())
}

#[test]
fn the_table_driven_ipu_conversion_matches_the_per_pixel_expression() -> Result<(), Box<dyn Error>>
{
    const WIDTH: usize = 64;
    const HEIGHT: usize = 32;
    let luma_bytes = WIDTH * HEIGHT;
    let chroma = luma_bytes / 4;
    let mut state = 0x2545_F491_4F6C_DD1D_u64;
    let mut planes = vec![0_u8; luma_bytes + chroma * 2];
    for slot in &mut planes {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        *slot = (state >> 33) as u8;
    }
    // Every extreme of both planes as well, so clamping is exercised.
    for (index, value) in [0_u8, 16, 128, 235, 255].into_iter().enumerate() {
        planes[index] = value;
        planes[luma_bytes + index] = value;
        planes[luma_bytes + chroma + index] = value;
    }
    let produced = yuv420_bt601_limited(&planes, WIDTH as u16, HEIGHT as u16)?;

    let mut expected = Vec::with_capacity(luma_bytes);
    let u_base = luma_bytes;
    let v_base = luma_bytes + chroma;
    for row in 0..HEIGHT {
        for column in 0..WIDTH {
            let y = (i32::from(planes[row * WIDTH + column]) - 16).max(0);
            let uv = (row / 2) * (WIDTH / 2) + column / 2;
            let u = i32::from(planes[u_base + uv]) - 128;
            let v = i32::from(planes[v_base + uv]) - 128;
            let lum = (0x95 * y) >> 6;
            let red = (lum + ((0xCC * v) >> 6) + 1) >> 1;
            let green = (lum + ((-0x68 * v) >> 6) + ((-0x32 * u) >> 6) + 1) >> 1;
            let blue = (lum + ((0x102 * u) >> 6) + 1) >> 1;
            expected.push(egui::Color32::from_rgb(
                red.clamp(0, 255) as u8,
                green.clamp(0, 255) as u8,
                blue.clamp(0, 255) as u8,
            ));
        }
    }
    assert_eq!(produced.len(), expected.len());
    assert!(
        produced == expected,
        "the table-driven conversion differs from the per-pixel expression"
    );
    Ok(())
}

#[derive(Clone)]
struct BytesFactory {
    disk: DiskIndex,
    bytes: Arc<[u8]>,
}

impl MovieSourceFactory for BytesFactory {
    fn open(&self) -> io::Result<Box<dyn AssetSource>> {
        Ok(Box::new(BytesSource {
            disk: self.disk,
            bytes: Arc::clone(&self.bytes),
        }))
    }

    fn label(&self) -> String {
        "encrypted test movie".to_owned()
    }
}

struct BytesSource {
    disk: DiskIndex,
    bytes: Arc<[u8]>,
}

impl AssetSource for BytesSource {
    fn revision(&self) -> io::Result<SourceRevision> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "test source has no persistent revision",
        ))
    }

    fn indices(&self) -> Vec<DiskIndex> {
        vec![self.disk]
    }

    fn size(&self, index: DiskIndex) -> io::Result<u64> {
        self.check_index(index)?;
        Ok(self.bytes.len() as u64)
    }

    fn read_range(&self, index: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        self.check_index(index)?;
        let start =
            usize::try_from(offset).map_err(|_| io::Error::other("test offset exceeds usize"))?;
        let length =
            usize::try_from(length).map_err(|_| io::Error::other("test length exceeds usize"))?;
        let end = start
            .checked_add(length)
            .ok_or_else(|| io::Error::other("test range overflow"))?;
        self.bytes
            .get(start..end)
            .map(ToOwned::to_owned)
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "test range"))
    }
}

impl BytesSource {
    fn check_index(&self, index: DiskIndex) -> io::Result<()> {
        if index == self.disk {
            Ok(())
        } else {
            Err(io::Error::new(io::ErrorKind::NotFound, "test disk"))
        }
    }
}

fn timestamp(prefix: u8, value: u64) -> [u8; 5] {
    [
        (prefix << 4) | (((value >> 30) as u8 & 7) << 1) | 1,
        (value >> 22) as u8,
        (((value >> 15) as u8 & 0x7f) << 1) | 1,
        (value >> 7) as u8,
        ((value as u8 & 0x7f) << 1) | 1,
    ]
}

fn pes(stream: u8, pts: u64, payload: &[u8]) -> io::Result<Vec<u8>> {
    let optional = timestamp(2, pts);
    let packet_length = 3_usize
        .checked_add(optional.len())
        .and_then(|value| value.checked_add(payload.len()))
        .ok_or_else(|| io::Error::other("test PES length overflow"))?;
    let packet_length =
        u16::try_from(packet_length).map_err(|_| io::Error::other("test PES exceeds u16"))?;
    let mut packet = vec![0, 0, 1, stream];
    packet.extend_from_slice(&packet_length.to_be_bytes());
    packet.extend_from_slice(&[0x80, 0x80, optional.len() as u8]);
    packet.extend_from_slice(&optional);
    packet.extend_from_slice(payload);
    Ok(packet)
}

fn pcm_block(left: i16, right: i16) -> Vec<u8> {
    let mut bytes = vec![0_u8; lycoris_audio::movie_pcm::MOVIE_PCM_BLOCK_BYTES];
    for frame in 0..lycoris_audio::movie_pcm::MOVIE_PCM_BLOCK_FRAMES {
        let offset = frame * 2;
        bytes[offset..offset + 2].copy_from_slice(&left.to_le_bytes());
        let right_offset = lycoris_audio::movie_pcm::MOVIE_PCM_PLANE_BYTES + offset;
        bytes[right_offset..right_offset + 2].copy_from_slice(&right.to_le_bytes());
    }
    bytes
}

/// An encrypted program stream, as the disc's movies are, carrying `video` (an
/// MPEG-2 elementary stream) in video PES packets that all start at PTS 9000,
/// then two PCM audio packets.
fn encrypted_fixture(video: &[u8]) -> io::Result<Arc<[u8]>> {
    let mut plain = program_stream_fixture(video)?;
    encrypt_fixture(&mut plain)?;
    Ok(Arc::from(plain))
}

/// [`encrypted_fixture`]'s program stream before encryption, as a mod may
/// supply a movie.
fn program_stream_fixture(video: &[u8]) -> io::Result<Vec<u8>> {
    let mut plain = vec![0, 0, 1, 0xba, 0x44, 0, 4, 0, 4, 1, 1, 0x27, 3, 0xf8];
    for chunk in video.chunks(4096) {
        plain.extend_from_slice(&pes(0xe0, 9_000, chunk)?);
    }
    let mut first_audio = vec![0xff, 0x90, 0, 0];
    first_audio.extend_from_slice(&pcm_block(123, -456));
    plain.extend_from_slice(&pes(0xbd, 9_000, &first_audio)?);
    let mut second_audio = vec![0xff, 0x90, 0, 0];
    second_audio.extend_from_slice(&pcm_block(789, -321));
    plain.extend_from_slice(&pes(0xbd, 12_840, &second_audio)?);

    let remainder = 0x800 - plain.len() % 0x800;
    if remainder < 6 {
        return Err(io::Error::other("test fixture cannot fit padding packet"));
    }
    plain.extend_from_slice(&[0, 0, 1, 0xbe]);
    plain.extend_from_slice(
        &u16::try_from(remainder - 6)
            .map_err(|_| io::Error::other("test padding exceeds u16"))?
            .to_be_bytes(),
    );
    plain.resize(plain.len() + remainder - 6, 0);
    plain.extend_from_slice(&[0, 0, 1, 0xb9]);
    plain.resize(plain.len() + 0x800 - 4, 0);
    Ok(plain)
}

fn encrypt_fixture(bytes: &mut [u8]) -> io::Result<()> {
    if !bytes.len().is_multiple_of(8) {
        return Err(io::Error::other("test movie is not qword aligned"));
    }
    let constants = [
        0x432f_9643_9f77_3428_u64,
        0x7726_fdc1_5439_f654,
        0x35f4_3793_9fff_7ccd,
        0x6432_7fcc_df7e_f358,
        0x5432_6789_3246_4312,
        0xccde_facd_3243_2146,
        0x4329_9f76_5832_1943,
        0x7739_fd01_4df7_3254,
    ];
    let key = MOVIE_CIPHER_KEY.as_bytes();
    let key0 = u64::from_le_bytes(
        key[..8]
            .try_into()
            .map_err(|_| io::Error::other("test key 0"))?,
    );
    let key1 = u64::from_le_bytes(
        key[8..]
            .try_into()
            .map_err(|_| io::Error::other("test key 1"))?,
    );
    for (index, qword) in bytes.as_chunks_mut::<8>().0.iter_mut().enumerate() {
        let mut plain = [0_u8; 8];
        plain.copy_from_slice(qword);
        let mask = [key0, key1][index & 1] ^ constants[index & 7];
        let counter = (index as u64 / 8) & 31;
        let encrypted = u64::from_le_bytes(plain)
            .wrapping_add(57)
            .wrapping_add(counter)
            ^ mask;
        qword.copy_from_slice(&encrypted.to_le_bytes());
    }
    Ok(())
}

fn builtin_source(movie_id: u16, video: &[u8]) -> io::Result<Arc<dyn MovieSourceFactory>> {
    let MovieSelection::File(descriptor) = resolve_movie(movie_id).map_err(io::Error::other)?
    else {
        return Err(io::Error::other(
            "test movie unexpectedly resolved as no-op",
        ));
    };
    Ok(Arc::new(BytesFactory {
        disk: descriptor.disk_index,
        bytes: encrypted_fixture(video)?,
    }))
}

fn request(movie_id: u16, video: &[u8]) -> io::Result<MovieStartRequest> {
    Ok(MovieStartRequest::new(
        MovieOwner::Script(ScriptOwnerToken {
            session_generation: 7,
            request_serial: 11,
        }),
        movie_id,
        builtin_source(movie_id, video)?,
    ))
}

type DrainedMovie = (Vec<MovieVideoFrame>, Vec<MovieAudioBlock>, MovieStatus);

fn drain_until_terminal(
    service: &mut MovieService,
    timeout: Duration,
) -> Result<DrainedMovie, Box<dyn Error>> {
    let mut video = Vec::new();
    let mut audio = Vec::new();
    let status = drain_movie(
        service,
        timeout,
        |frame| video.push(frame),
        |block| audio.push(block),
    )?;
    Ok((video, audio, status))
}

fn drain_movie(
    service: &mut MovieService,
    timeout: Duration,
    mut video: impl FnMut(MovieVideoFrame),
    mut audio: impl FnMut(MovieAudioBlock),
) -> Result<MovieStatus, Box<dyn Error>> {
    let deadline = Instant::now() + timeout;
    loop {
        while let Some(frame) = service.try_next_video() {
            video(frame);
        }
        while let Some(block) = service.try_next_audio() {
            audio(block);
        }
        let status = service.status();
        match status.phase {
            MoviePhase::Completed => return Ok(status),
            MoviePhase::Failed => {
                return Err(status
                    .failure
                    .map_or_else(
                        || "movie failed without detail".to_owned(),
                        |value| value.to_string(),
                    )
                    .into());
            }
            _ if Instant::now() >= deadline => {
                return Err(format!("movie service timeout in {:?}", status.phase).into());
            }
            _ => thread::sleep(Duration::from_millis(2)),
        }
    }
}

#[test]
fn builtin_service_streams_timestamped_yuv_and_typed_pcm_with_bounded_queues()
-> Result<(), Box<dyn Error>> {
    let Some(bytes) = builtin_fixture() else {
        return Ok(());
    };
    let mut service = MovieService::new();
    let epoch = service.start(request(5, &bytes)?)?;
    let (video, audio, status) = drain_until_terminal(&mut service, Duration::from_secs(20))?;
    assert_eq!(video.len() as u64, BUILTIN_FIXTURE_PICTURES);
    assert!(video.iter().all(|frame| frame.epoch == epoch));
    assert!(
        video
            .iter()
            .map(|frame| frame.index)
            .eq(0..BUILTIN_FIXTURE_PICTURES)
    );
    assert_eq!(video[0].pts, Timestamp90Khz(BUILTIN_FIRST_PTS));
    assert_eq!(
        video[1].pts,
        Timestamp90Khz(BUILTIN_FIRST_PTS + BUILTIN_PICTURE_TICKS)
    );
    // The stream's 64x48, not the catalog's 640x448.
    assert!(
        video
            .iter()
            .all(|frame| (frame.width, frame.height, frame.pixels.len()) == (64, 48, 64 * 48))
    );
    let sequence = status.sequence.ok_or("movie has no sequence")?;
    assert_eq!((sequence.width, sequence.height), (64, 48));
    assert_eq!(audio.len(), 1);
    assert_eq!(audio[0].codec, MovieAudioCodec::Pcm);
    assert!(!audio[0].source_primed);
    assert_eq!(audio[0].frames.len(), MOVIE_PCM_TRANSFER_FRAMES);
    assert_eq!(audio[0].frames[0], [123, -456]);
    assert_eq!(audio[0].frames[1024], [789, -321]);
    assert_eq!(status.audio_packets, 2);
    assert_eq!(status.presented_frames, BUILTIN_FIXTURE_PICTURES);
    assert!(!status.audio_primed);
    assert!(status.video_frames_queue.high_water <= VIDEO_FRAME_QUEUE_DEPTH);
    assert!(status.audio_blocks_queue.high_water <= AUDIO_BLOCK_QUEUE_DEPTH);
    let backend = status.backend.ok_or("the status carries decoder detail")?;
    assert_eq!(backend.command, BUILTIN_DECODER_COMMAND);
    assert_eq!(backend.outcome.as_deref(), Some("completed"));
    Ok(())
}

#[test]
fn stop_joins_the_builtin_worker_blocked_by_the_ready_picture_queue() -> Result<(), Box<dyn Error>>
{
    let Some(bytes) = builtin_fixture() else {
        return Ok(());
    };
    let mut service = MovieService::new();
    let epoch = service.start(request(5, &bytes)?)?;
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let status = service.status();
        if status.video_frames_queue.high_water == VIDEO_FRAME_QUEUE_DEPTH {
            break;
        }
        if status.phase == MoviePhase::Failed {
            return Err(status
                .failure
                .map_or_else(|| "movie failed".to_owned(), |failure| failure.to_string())
                .into());
        }
        if Instant::now() >= deadline {
            return Err("the built-in decoder did not fill the frame queue".into());
        }
        thread::sleep(Duration::from_millis(2));
    }
    let start = Instant::now();
    service.stop();
    assert!(start.elapsed() < Duration::from_secs(5));
    let status = service.status();
    assert_eq!(status.phase, MoviePhase::Stopped);
    assert_eq!(status.stop_reason, Some(StopReason::Requested));
    assert!(status.epoch > epoch);
    assert!(service.try_next_video().is_none());
    Ok(())
}

#[test]
fn active_owner_is_exclusive_and_seek_invalidates_the_epoch() -> Result<(), Box<dyn Error>> {
    let Some(bytes) = builtin_fixture() else {
        return Ok(());
    };
    let target = Timestamp90Khz(BUILTIN_FIRST_PTS + 2 * BUILTIN_PICTURE_TICKS);
    let mut service = MovieService::new();
    let first = service.start(request(5, &bytes)?)?;
    assert!(matches!(
        service.start(request(5, &bytes)?),
        Err(StartError::AlreadyActive { .. })
    ));
    assert!(service.pause());
    assert!(service.try_next_video().is_none());
    let second = service.seek(target)?;
    assert!(second > first);
    let (video, _, _) = drain_until_terminal(&mut service, Duration::from_secs(20))?;
    assert!(video.first().is_some_and(|frame| frame.pts == target));
    assert!(video.iter().all(|frame| frame.epoch == second));
    Ok(())
}

/// `test-support/mpeg2/ipb-progressive.m2v`: 64x48, 24 pictures, IPB with two
/// B pictures per anchor and closed GOPs. `None` (with a note) when the
/// fixture has not been generated in this checkout.
fn builtin_fixture() -> Option<Vec<u8>> {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-support/mpeg2/ipb-progressive.m2v");
    match std::fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(error) => {
            eprintln!("skipping: {} is unavailable: {error}", path.display());
            None
        }
    }
}

const BUILTIN_FIXTURE_PICTURES: u64 = 24;
const BUILTIN_FIRST_PTS: u64 = 9_000;
/// 90 kHz ticks per picture at the 30/1 rate the shared clock is given.
const BUILTIN_PICTURE_TICKS: u64 = 3_000;

/// The source worker's half of the contract: the sequence and first PTS are
/// on the shared clock, and the elementary stream arrives in packet-sized
/// chunks that split start codes arbitrarily.
fn builtin_inputs(
    bytes: &[u8],
) -> Result<(SharedProgress, TrackedReceiver<Vec<u8>>), Box<dyn Error>> {
    let shared = SharedProgress::new();
    {
        let mut clock = lock(&shared.video_clock);
        clock.sequence = Some(MovieSequence {
            width: 64,
            height: 48,
            frame_rate: FrameRate {
                numerator: 30,
                denominator: 1,
            },
        });
        clock.first_pts = Some(Timestamp90Khz(BUILTIN_FIRST_PTS));
    }
    let (packets, input) = tracked_channel::<Vec<u8>>(VIDEO_PACKET_QUEUE_DEPTH);
    for chunk in bytes.chunks(997) {
        packets
            .try_send(chunk.to_vec())
            .map_err(|_| "the packet queue holds the whole fixture")?;
    }
    Ok((shared, input))
}

fn drain_frames(frames: &TrackedReceiver<MovieVideoFrame>) -> Vec<MovieVideoFrame> {
    let mut drained = Vec::new();
    while let Ok(frame) = frames.try_recv() {
        drained.push(frame);
    }
    drained
}

#[test]
fn builtin_decoder_publishes_every_picture_in_order_with_index_pts() -> Result<(), Box<dyn Error>> {
    let Some(bytes) = builtin_fixture() else {
        return Ok(());
    };
    let (shared, input) = builtin_inputs(&bytes)?;
    let (output, frames) = tracked_channel::<MovieVideoFrame>(32);
    let (cancel, paused) = (AtomicBool::new(false), AtomicBool::new(false));
    run_video_builtin(1, None, input, output, &cancel, &paused, &shared)?;
    let frames = drain_frames(&frames);
    assert_eq!(frames.len() as u64, BUILTIN_FIXTURE_PICTURES);
    for (expected, frame) in (0_u64..).zip(&frames) {
        assert_eq!(frame.index, expected);
        assert_eq!(
            frame.pts,
            Timestamp90Khz(BUILTIN_FIRST_PTS + expected * BUILTIN_PICTURE_TICKS)
        );
        assert_eq!(
            (frame.width, frame.height, frame.pixels.len()),
            (64, 48, 64 * 48)
        );
    }
    assert_eq!(
        shared.decoded_frames.load(Ordering::Acquire),
        BUILTIN_FIXTURE_PICTURES
    );
    assert_eq!(
        shared.decode_interval.snapshot().count,
        BUILTIN_FIXTURE_PICTURES - 1
    );
    assert_eq!(shared.convert.snapshot().count, BUILTIN_FIXTURE_PICTURES);
    let backend = shared
        .backend_diagnostics()
        .ok_or("the built-in path records its diagnostics")?;
    assert_eq!(backend.command, BUILTIN_DECODER_COMMAND);
    assert_eq!(backend.outcome.as_deref(), Some("completed"));
    Ok(())
}

#[test]
fn builtin_decoder_seek_skips_pictures_before_the_target() -> Result<(), Box<dyn Error>> {
    let Some(bytes) = builtin_fixture() else {
        return Ok(());
    };
    let (shared, input) = builtin_inputs(&bytes)?;
    let (output, frames) = tracked_channel::<MovieVideoFrame>(32);
    let (cancel, paused) = (AtomicBool::new(false), AtomicBool::new(false));
    let target = Timestamp90Khz(BUILTIN_FIRST_PTS + 10 * BUILTIN_PICTURE_TICKS);
    run_video_builtin(1, Some(target), input, output, &cancel, &paused, &shared)?;
    let frames = drain_frames(&frames);
    let first = frames
        .first()
        .ok_or("pictures after the target are published")?;
    assert_eq!((first.index, first.pts), (10, target));
    assert_eq!(frames.len() as u64, BUILTIN_FIXTURE_PICTURES - 10);
    // Skipped pictures still count toward the index, so the clock stays put.
    assert_eq!(
        shared.decoded_frames.load(Ordering::Acquire),
        BUILTIN_FIXTURE_PICTURES
    );
    Ok(())
}

#[test]
fn builtin_decoder_cancel_mid_stream_stops_promptly() -> Result<(), Box<dyn Error>> {
    let Some(bytes) = builtin_fixture() else {
        return Ok(());
    };
    let (shared, input) = builtin_inputs(&bytes)?;
    // Two ready-picture slots: the worker blocks on backpressure mid-stream.
    let (output, frames) = tracked_channel::<MovieVideoFrame>(2);
    let (cancel, paused) = (AtomicBool::new(false), AtomicBool::new(false));
    let (received, stopped_in) = thread::scope(|scope| -> Result<_, Box<dyn Error>> {
        let worker =
            scope.spawn(|| run_video_builtin(1, None, input, output, &cancel, &paused, &shared));
        let mut received = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        while received.len() < 3 {
            if Instant::now() >= deadline {
                cancel.store(true, Ordering::Release);
                return Err("the built-in decoder published no pictures".into());
            }
            match frames.try_recv() {
                Ok(frame) => received.push(frame),
                Err(_) => thread::sleep(Duration::from_millis(1)),
            }
        }
        cancel.store(true, Ordering::Release);
        let cancelled = Instant::now();
        let result = worker
            .join()
            .map_err(|_| "the built-in video worker panicked")?;
        let stopped_in = cancelled.elapsed();
        result?;
        Ok((received, stopped_in))
    })?;
    assert!(
        stopped_in < Duration::from_secs(1),
        "cancel took {stopped_in:?}"
    );
    assert!(received.iter().map(|frame| frame.index).eq(0..3));
    assert!(
        shared.decoded_frames.load(Ordering::Acquire) < BUILTIN_FIXTURE_PICTURES,
        "a cancelled decoder must not run to the end of the stream"
    );
    let backend = shared
        .backend_diagnostics()
        .ok_or("the built-in path records its diagnostics")?;
    assert_eq!(backend.outcome.as_deref(), Some("cancelled"));
    Ok(())
}

#[test]
fn picture_start_codes_are_counted_across_packet_boundaries() {
    // A sequence header, three pictures, a slice, and zero stuffing before
    // the second picture.
    let stream: Vec<u8> = [
        &[0, 0, 1, 0xb3, 1, 2][..],
        &[0, 0, 1, 0, 9, 9, 0, 0, 1, 1, 7][..],
        &[0, 0, 0, 1, 0, 5][..],
        &[0, 0, 1, 0][..],
    ]
    .concat();
    assert_eq!(PictureStartCounter::default().push(&stream), 3);
    for first in 0..=stream.len() {
        for second in first..=stream.len() {
            let mut counter = PictureStartCounter::default();
            let counted = counter.push(&stream[..first])
                + counter.push(&stream[first..second])
                + counter.push(&stream[second..]);
            assert_eq!(counted, 3, "packets split at {first} and {second}");
        }
    }
}

#[test]
fn decoded_audio_waits_aside_only_while_the_decoder_is_short_of_pictures() {
    // Fewer compressed pictures than the lead: the worker keeps reading.
    assert!(audio_may_wait_for_video(10, 0, 0));
    assert!(audio_may_wait_for_video(
        MOVIE_VIDEO_LEAD_PICTURES - 1,
        0,
        MOVIE_AUDIO_BACKLOG_FRAMES
    ));
    // Enough pictures in hand: wait for audio room, as before.
    assert!(!audio_may_wait_for_video(MOVIE_VIDEO_LEAD_PICTURES, 0, 0));
    assert!(!audio_may_wait_for_video(
        400 + MOVIE_VIDEO_LEAD_PICTURES,
        400,
        0
    ));
    // The set-aside audio is bounded whatever the video needs.
    assert!(!audio_may_wait_for_video(
        0,
        0,
        MOVIE_AUDIO_BACKLOG_FRAMES + 1
    ));
    // A decoder count ahead of the source's never underflows.
    assert!(audio_may_wait_for_video(3, 5, 0));
}

/// The disc's movies 8 and 9 carry their SAC audio up to 39 s ahead of their
/// pictures. A full decoded-audio queue must not stop the source worker while
/// the decoder needs pictures, and nothing set aside may be lost or reordered.
#[test]
fn a_full_audio_queue_does_not_stop_the_source_while_the_decoder_needs_pictures()
-> Result<(), Box<dyn Error>> {
    let cancel = AtomicBool::new(false);
    let paused = AtomicBool::new(false);
    let shared = SharedProgress::new();
    let (sender, receiver) = tracked_channel(1);
    let mut publisher = AudioPublisher::new(3, None, sender);
    // The decoder has no compressed pictures in hand.
    for value in 1..=3_i16 {
        publisher.publish(
            MovieAudioCodec::Sac,
            &[[value, -value]; 4],
            &cancel,
            &paused,
            &shared,
            true,
        )?;
    }
    assert_eq!(publisher.backlog.len(), 2);
    assert_eq!(publisher.backlog_frames, 8);
    let mut heard = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    while heard.len() < 3 {
        if Instant::now() >= deadline {
            return Err("set-aside audio never reached the queue".into());
        }
        while let Ok(block) = receiver.try_recv() {
            heard.push(block);
        }
        publisher.flush_backlog()?;
    }
    assert_eq!(
        heard
            .iter()
            .map(|block| (block.start_sample, block.frames[0]))
            .collect::<Vec<_>>(),
        [(0, [1, -1]), (4, [2, -2]), (8, [3, -3])]
    );
    assert!(publisher.backlog.is_empty());
    assert_eq!(publisher.backlog_frames, 0);

    // With the decoder's lead in hand, a full queue stops the worker again.
    shared
        .demuxed_pictures
        .store(MOVIE_VIDEO_LEAD_PICTURES, Ordering::Release);
    publisher.publish(
        MovieAudioCodec::Sac,
        &[[4, -4]; 4],
        &cancel,
        &paused,
        &shared,
        true,
    )?;
    let waited = thread::scope(|scope| {
        let _canceller = scope.spawn(|| {
            thread::sleep(Duration::from_millis(50));
            cancel.store(true, Ordering::Release);
        });
        publisher.publish(
            MovieAudioCodec::Sac,
            &[[5, -5]; 4],
            &cancel,
            &paused,
            &shared,
            true,
        )
    });
    assert!(
        waited.is_err(),
        "a decoder with pictures in hand must not let audio pile up"
    );
    Ok(())
}

/// A plain program stream (a mod's movie) plays as is, with the same pictures
/// and sound as the disc's encrypted file of the same stream.
#[test]
fn a_plain_program_stream_plays_as_is_and_the_encrypted_file_still_decrypts()
-> Result<(), Box<dyn Error>> {
    let Some(bytes) = builtin_fixture() else {
        return Ok(());
    };
    let plain = program_stream_fixture(&bytes)?;
    let encrypted = encrypted_fixture(&bytes)?;
    assert!(lycoris_movie::is_plain_program_stream(&plain));
    assert!(!lycoris_movie::is_plain_program_stream(&encrypted));
    let MovieSelection::File(descriptor) = resolve_movie(5)? else {
        return Err("movie 5 unexpectedly resolved as no-op".into());
    };
    let mut played = Vec::new();
    for file in [Arc::<[u8]>::from(plain), encrypted] {
        let factory: Arc<dyn MovieSourceFactory> = Arc::new(BytesFactory {
            disk: descriptor.disk_index,
            bytes: file,
        });
        let mut service = MovieService::new();
        service.start(MovieStartRequest::new(
            MovieOwner::Script(ScriptOwnerToken {
                session_generation: 7,
                request_serial: 11,
            }),
            5,
            factory,
        ))?;
        let (video, audio, _) = drain_until_terminal(&mut service, Duration::from_secs(20))?;
        let pictures: Vec<_> = video
            .into_iter()
            .map(|frame| (frame.index, frame.pts, frame.pixels))
            .collect();
        let sound: Vec<_> = audio.into_iter().map(|block| block.frames).collect();
        played.push((pictures, sound));
    }
    assert_eq!(played[0].0.len() as u64, BUILTIN_FIXTURE_PICTURES);
    assert_eq!(played[0].1.len(), 1);
    assert!(
        played[0] == played[1],
        "the plain and encrypted files play differently"
    );
    Ok(())
}
