use super::*;
use lycoris_formats::revision::SourceRevision;
use std::{
    error::Error,
    time::{Duration, Instant},
};

const FRAME_COUNT: u64 = 6;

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
fn the_table_driven_console_ipu_conversion_matches_the_per_pixel_expression()
-> Result<(), Box<dyn Error>> {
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

fn encrypted_fixture(width: u16, height: u16) -> io::Result<Arc<[u8]>> {
    let mut plain = vec![0, 0, 1, 0xba, 0x44, 0, 4, 0, 4, 1, 1, 0x27, 3, 0xf8];
    // MPEG aspect 2, rate code 5 (30 Hz).
    plain.extend_from_slice(&pes(
        0xe0,
        9_000,
        &[
            0,
            0,
            1,
            0xb3,
            (width >> 4) as u8,
            ((width & 0xf) << 4 | (height >> 8)) as u8,
            height as u8,
            0x25,
            0xaa,
            0xbb,
        ],
    )?);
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
    encrypt_retail(&mut plain)?;
    Ok(Arc::from(plain))
}

fn encrypt_retail(bytes: &mut [u8]) -> io::Result<()> {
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

fn fake_source(movie_id: u16, width: u16, height: u16) -> io::Result<Arc<dyn MovieSourceFactory>> {
    let MovieSelection::File(descriptor) = resolve_movie(movie_id).map_err(io::Error::other)?
    else {
        return Err(io::Error::other(
            "test movie unexpectedly resolved as no-op",
        ));
    };
    Ok(Arc::new(BytesFactory {
        disk: descriptor.disk_index,
        bytes: encrypted_fixture(width, height)?,
    }))
}

#[cfg(windows)]
fn fake_backend(frame_count: u64, width: u16, height: u16) -> io::Result<ExternalMpeg2Backend> {
    let root = std::env::var_os("SystemRoot")
        .ok_or_else(|| io::Error::other("SystemRoot is unavailable"))?;
    let executable = PathBuf::from(root).join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let frame_bytes = yuv420_frame_bytes(width, height)?;
    let script = format!(
        "$i=[Console]::OpenStandardInput();$b=New-Object byte[] 4096;while(($n=$i.Read($b,0,$b.Length))-gt 0){{}};$o=[Console]::OpenStandardOutput();$f=New-Object byte[] {frame_bytes};for($j=0;$j-lt{frame_count};$j++){{$f[0]=[byte]$j;$o.Write($f,0,$f.Length)}};$o.Flush()"
    );
    Ok(ExternalMpeg2Backend::helper(
        executable,
        vec![
            OsString::from("-NoLogo"),
            OsString::from("-NoProfile"),
            OsString::from("-NonInteractive"),
            OsString::from("-Command"),
            OsString::from(script),
        ],
    ))
}

#[cfg(not(windows))]
fn fake_backend(frame_count: u64, width: u16, height: u16) -> io::Result<ExternalMpeg2Backend> {
    let frame_bytes = yuv420_frame_bytes(width, height)?;
    let script =
        format!("cat >/dev/null; dd if=/dev/zero bs={frame_bytes} count={frame_count} 2>/dev/null");
    Ok(ExternalMpeg2Backend::helper(
        PathBuf::from("sh"),
        vec![OsString::from("-c"), OsString::from(script)],
    ))
}

/// A decoder that rejects its argument list: it writes FFmpeg's own
/// unknown-option diagnostics, exits non-zero and never reads stdin, so the
/// source worker encounters a broken pipe.
#[cfg(windows)]
fn rejecting_backend() -> io::Result<ExternalMpeg2Backend> {
    let root = std::env::var_os("SystemRoot")
        .ok_or_else(|| io::Error::other("SystemRoot is unavailable"))?;
    let executable = PathBuf::from(root).join("System32/WindowsPowerShell/v1.0/powershell.exe");
    Ok(ExternalMpeg2Backend::helper(
        executable,
        vec![
            OsString::from("-NoLogo"),
            OsString::from("-NoProfile"),
            OsString::from("-NonInteractive"),
            OsString::from("-Command"),
            OsString::from("[Console]::Error.WriteLine(\"Unrecognized option 'vsync'.\");exit 8"),
        ],
    ))
}

#[cfg(not(windows))]
fn rejecting_backend() -> io::Result<ExternalMpeg2Backend> {
    Ok(ExternalMpeg2Backend::helper(
        PathBuf::from("sh"),
        vec![
            OsString::from("-c"),
            OsString::from("echo \"Unrecognized option 'vsync'.\" >&2; exit 8"),
        ],
    ))
}

fn request(movie_id: u16, frame_count: u64) -> io::Result<MovieStartRequest> {
    request_with_dimensions(movie_id, frame_count, 640, 448)
}

fn request_with_dimensions(
    movie_id: u16,
    frame_count: u64,
    width: u16,
    height: u16,
) -> io::Result<MovieStartRequest> {
    Ok(MovieStartRequest::new(
        MovieOwner::Script(ScriptOwnerToken {
            session_generation: 7,
            request_serial: 11,
        }),
        movie_id,
        fake_source(movie_id, width, height)?,
        fake_backend(frame_count, width, height)?,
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
fn fake_process_streams_timestamped_yuv_and_typed_pcm_with_bounded_queues()
-> Result<(), Box<dyn Error>> {
    let mut service = MovieService::new();
    let epoch = service.start(request(5, FRAME_COUNT)?)?;
    let (video, audio, status) = drain_until_terminal(&mut service, Duration::from_secs(20))?;
    assert_eq!(video.len() as u64, FRAME_COUNT);
    assert!(video.iter().all(|frame| frame.epoch == epoch));
    assert_eq!(video[0].pts, Timestamp90Khz(9_000));
    assert_eq!(video[1].pts, Timestamp90Khz(12_000));
    assert_eq!(video[0].pixels.len(), 640 * 448);
    assert_eq!(audio.len(), 1);
    assert_eq!(audio[0].codec, MovieAudioCodec::Pcm);
    assert!(!audio[0].source_primed);
    assert_eq!(audio[0].frames.len(), MOVIE_PCM_TRANSFER_FRAMES);
    assert_eq!(audio[0].frames[0], [123, -456]);
    assert_eq!(audio[0].frames[1024], [789, -321]);
    assert_eq!(status.video_packets, 1);
    assert_eq!(status.audio_packets, 2);
    assert_eq!(status.presented_frames, FRAME_COUNT);
    assert!(!status.audio_primed);
    assert!(status.video_frames_queue.high_water <= VIDEO_FRAME_QUEUE_DEPTH);
    assert!(status.audio_blocks_queue.high_water <= AUDIO_BLOCK_QUEUE_DEPTH);
    Ok(())
}

#[test]
fn movie_frames_use_the_stream_dimensions_instead_of_catalog_dimensions()
-> Result<(), Box<dyn Error>> {
    let mut service = MovieService::new();
    service.start(request_with_dimensions(5, 2, 320, 240)?)?;
    let (video, audio, status) = drain_until_terminal(&mut service, Duration::from_secs(20))?;
    assert_eq!(status.phase, MoviePhase::Completed);
    assert_eq!(video.len(), 2);
    assert!(
        video
            .iter()
            .all(|frame| (frame.width, frame.height, frame.pixels.len()) == (320, 240, 320 * 240))
    );
    assert_eq!(video[0].pts, Timestamp90Khz(9_000));
    assert_eq!(video[1].pts, Timestamp90Khz(12_000));
    let sequence = status.sequence.ok_or("movie has no sequence")?;
    assert_eq!((sequence.width, sequence.height), (320, 240));
    assert_eq!(audio.len(), 1);
    Ok(())
}

fn read_fixture_output(
    bytes: &[u8],
    dimensions: Option<(u16, u16)>,
) -> io::Result<Vec<MovieVideoFrame>> {
    let shared = SharedProgress::new();
    lock(&shared.video_clock).sequence = dimensions.map(|(width, height)| MovieSequence {
        width,
        height,
        frame_rate: FrameRate {
            numerator: 30,
            denominator: 1,
        },
    });
    let control = VideoReaderShared {
        cancel: Arc::new(AtomicBool::new(false)),
        paused: AtomicBool::new(false),
    };
    let decoded = AtomicU64::new(0);
    let (sender, receiver) = tracked_channel(2);
    read_video_output(bytes, 1, None, sender, &control, &decoded, &shared)?;
    let mut result = Vec::new();
    while let Ok(frame) = receiver.try_recv() {
        result.push(frame);
    }
    Ok(result)
}

#[test]
fn frame_reader_finishes_on_eof_before_header_and_rejects_output_without_header()
-> Result<(), Box<dyn Error>> {
    assert!(read_fixture_output(&[], None)?.is_empty());
    assert_eq!(
        read_fixture_output(&[0], None).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    Ok(())
}

#[test]
fn frame_reader_rejects_invalid_geometry_and_partial_frames() {
    for dimensions in [(0, 2), (2, 0), (1, 2), (2, 1)] {
        assert_eq!(
            read_fixture_output(&[0], Some(dimensions))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
    }
    assert_eq!(
        read_fixture_output(&[0], Some((2, 2))).unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
}

#[test]
fn compressed_audio_priming_is_false_below_and_true_at_each_exact_threshold()
-> Result<(), Box<dyn Error>> {
    for (codec, threshold) in [
        (MovieAudioCodec::Pcm, MOVIE_PCM_PRIME_BYTES),
        (MovieAudioCodec::Sac, MOVIE_SAC_PRIME_BYTES),
    ] {
        let shared = SharedProgress::new();
        let below = usize::try_from(threshold - 1)?;
        assert!(!shared.record_compressed_audio(codec, below)?);
        assert!(!shared.audio_primed.load(Ordering::Acquire));

        let (sender, receiver) = tracked_channel(2);
        let mut publisher = AudioPublisher {
            epoch: 9,
            seek_target: None,
            sender,
            origin: Some(Timestamp90Khz(3_000)),
            decoded_samples: 0,
        };
        let cancel = AtomicBool::new(false);
        let paused = AtomicBool::new(false);
        publisher.publish(codec, &[[1, -1]], &cancel, &paused, &shared, false)?;
        assert!(!receiver.try_recv()?.source_primed);

        assert!(shared.record_compressed_audio(codec, 1)?);
        publisher.publish(codec, &[[2, -2]], &cancel, &paused, &shared, true)?;
        assert!(receiver.try_recv()?.source_primed);
        assert!(shared.audio_primed.load(Ordering::Acquire));
    }
    Ok(())
}

#[test]
fn stop_kills_and_joins_a_fake_process_blocked_by_the_ready_picture_queue()
-> Result<(), Box<dyn Error>> {
    let mut service = MovieService::new();
    let epoch = service.start(request(5, 64)?)?;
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
            return Err("fake decoder did not fill the frame queue".into());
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
    let mut service = MovieService::new();
    let first = service.start(request(5, FRAME_COUNT)?)?;
    assert!(matches!(
        service.start(request(5, FRAME_COUNT)?),
        Err(StartError::AlreadyActive { .. })
    ));
    assert!(service.pause());
    assert!(service.try_next_video().is_none());
    let second = service.seek(Timestamp90Khz(15_000))?;
    assert!(second > first);
    let (video, _, _) = drain_until_terminal(&mut service, Duration::from_secs(20))?;
    assert!(
        video
            .first()
            .is_some_and(|frame| frame.pts >= Timestamp90Khz(15_000))
    );
    assert!(video.iter().all(|frame| frame.epoch == second));
    Ok(())
}

#[test]
fn missing_external_backend_is_a_visible_general_failure() -> Result<(), Box<dyn Error>> {
    let mut request = request(5, 1)?;
    request.backend =
        ExternalMpeg2Backend::explicit(PathBuf::from("lycoris-missing-movie-decoder-7f77b4d6"))?;
    let mut service = MovieService::new();
    service.start(request)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let status = service.status();
        if status.phase == MoviePhase::Failed {
            let failure = status
                .failure
                .ok_or("missing backend failure has no detail")?;
            assert_eq!(failure.stage, MovieFailureStage::VideoBackend);
            assert!(
                failure
                    .message
                    .contains("configure an explicit executable or PATH")
            );
            break;
        }
        if Instant::now() >= deadline {
            return Err("missing backend did not settle as failed".into());
        }
        thread::sleep(Duration::from_millis(2));
    }
    service.stop();
    Ok(())
}

/// The movie SAC decoder ran at gain zero, which is exact digital silence
/// rather than a quiet stream: Pass3 stores `window * gain + bias` for
/// every one of its 256 output vectors (`window::apply_gain_bias_with_
/// register`), so a zero gain leaves only the +-0.5 rounding bias, and the
/// final FTOI0 (`output::convert`) truncates that to zero. This asserts
/// both halves — that zero is silence, and that the value the movie now
/// uses is the engine's settled stream control rather than a fitted one.
#[test]
fn a_zero_gain_is_digital_silence_and_the_movie_uses_the_settled_control()
-> Result<(), Box<dyn Error>> {
    use lycoris_formats::sac::gain;
    let mut arithmetic = Portable::default();
    // Csd 0x2c18-0x2c44 over the initialised control and the ramp target.
    assert_eq!(movie_sac_gain(), 32_511);
    assert_eq!(
        lycoris_audio::bgm_schedule::stream_header_gain(MOVIE_SAC_STREAM_CONTROL, 127),
        movie_sac_gain()
    );
    // The vector Pass3 multiplies every window sample by.
    assert_eq!(gain::prepare(0, &mut arithmetic)?, [0; 4]);
    assert_ne!(gain::prepare(movie_sac_gain(), &mut arithmetic)?, [0; 4]);
    // What survives a zero gain: bias only, then FTOI0.
    for signs in [0x00_u8, 0x80] {
        let value = lycoris_formats::sac::window::apply_gain_bias(
            [0x4780_0000; 4],
            [0; 4],
            signs,
            &mut arithmetic,
        )?;
        let words = lycoris_formats::sac::output::convert(&[value; 256], &mut arithmetic)?;
        assert!(
            words.iter().flatten().all(|word| *word == 0),
            "a zero gain must leave nothing but the rounding bias, which FTOI0 truncates"
        );
    }
    Ok(())
}

/// A movie whose every queue and device counter is perfect can still be
/// silent, so the decoder's own level is measured. The peak is a `u32`
/// because `i16::MIN.unsigned_abs()` is 32768.
#[test]
fn the_audio_level_separates_a_silent_decoder_from_a_quiet_one() {
    let shared = SharedProgress::new();
    assert_eq!(shared.audio_level(), MovieAudioLevel::default());
    assert!(!shared.audio_level().silent());
    shared.record_audio_level(&[[0, 0]; 1024]);
    assert!(shared.audio_level().silent());
    assert_eq!(shared.audio_level().blocks, 1);
    assert_eq!(shared.audio_level().silent_blocks, 1);
    assert_eq!(shared.audio_level().samples, 2048);
    assert_eq!(shared.audio_level().rms(), 0.0);
    // One block of full-scale negative samples: the peak is 32768 and the
    // RMS over both blocks is sqrt(32768^2 / 2).
    shared.record_audio_level(&[[i16::MIN, i16::MIN]; 1024]);
    let level = shared.audio_level();
    assert!(!level.silent());
    assert_eq!(level.blocks, 2);
    assert_eq!(level.silent_blocks, 1);
    assert_eq!(level.peak, 32_768);
    assert_eq!(level.samples, 4096);
    assert!((level.rms() - 23_170.475).abs() < 0.01, "{}", level.rms());
    assert!(level.to_string().contains("silent_blocks=1"));
}

/// Every pacing figure a movie report quotes comes out of this histogram,
/// so its percentiles are asserted rather than trusted. They are bucket
/// upper bounds, never interpolated values.
#[test]
fn the_pacing_histogram_reports_bounded_percentiles_and_never_allocates() {
    let histogram = Histogram::default();
    assert_eq!(histogram.snapshot(), TimingSummary::default());
    // Ninety-five samples at about 1 ms and five at about 100 ms: the
    // shape a presenter that mostly keeps up and occasionally stalls has.
    for _ in 0..95 {
        histogram.record_micros(1_000);
    }
    for _ in 0..5 {
        histogram.record_micros(100_000);
    }
    let summary = histogram.snapshot();
    assert_eq!(summary.count, 100);
    assert_eq!(summary.max_micros, 100_000);
    assert_eq!(summary.total_micros, 95 * 1_000 + 5 * 100_000);
    assert_eq!(summary.p50_micros, 1_024);
    assert_eq!(summary.p95_micros, 1_024);
    histogram.record_micros(100_000);
    assert_eq!(histogram.snapshot().p95_micros, 131_072);
    // Zero is a real reading, not a missing one.
    let zero = Histogram::default();
    zero.record_micros(0);
    assert_eq!(zero.snapshot().p50_micros, 1);
}

/// The picture clock is derived from the MPEG sequence rate and the
/// decoded picture index, so the decoder must publish exactly the pictures
/// it decoded. `-vsync` was removed in FFmpeg 9 and `-fps_mode` does not
/// exist before FFmpeg 5, so the spelling is resolved from the configured
/// executable's own answer rather than assumed.
#[test]
fn frame_sync_option_follows_the_executable_option_set() {
    assert_eq!(
        FrameSyncOption::FpsModePassthrough.arguments(),
        ["-fps_mode", "passthrough"]
    );
    assert_eq!(FrameSyncOption::VsyncZero.arguments(), ["-vsync", "0"]);
    // FFmpeg 9.0.1 rejecting the removed option.
    assert_eq!(
        FrameSyncOption::classify(
            b"Unrecognized option 'vsync'.\nError splitting the argument list: Option not found"
        ),
        FrameSyncOption::VsyncZero
    );
    // FFmpeg 8.1.1 and 9.0.1 accepting `-fps_mode`: nothing about the
    // option reaches stderr.
    assert_eq!(
        FrameSyncOption::classify(b""),
        FrameSyncOption::FpsModePassthrough
    );
}

/// A decoder argument error must retain the command line, exit status and
/// bounded stderr even when closing stdin also breaks the source worker's pipe.
#[test]
fn a_rejecting_decoder_is_reported_with_its_command_exit_and_stderr() -> Result<(), Box<dyn Error>>
{
    let mut service = MovieService::new();
    let mut start = request(5, FRAME_COUNT)?;
    start.backend = rejecting_backend()?;
    service.start(start)?;
    let error = drain_until_terminal(&mut service, Duration::from_secs(20))
        .err()
        .ok_or("a rejecting decoder must fail the movie")?
        .to_string();
    assert!(
        error.contains("VideoBackend") && error.contains("Unrecognized option"),
        "reported failure must name the decoder cause: {error}"
    );
    assert!(
        !error.contains("queue disconnected"),
        "the bounded-queue consequence must not be the reported cause: {error}"
    );
    let status = service.status();
    let backend = status
        .backend
        .ok_or("the status must carry decoder detail")?;
    assert!(backend.command.contains("-fps_mode") || backend.command.contains("-Command"));
    assert!(
        backend
            .exit_status
            .as_deref()
            .is_some_and(|status| status.contains('8')),
        "exit status must be recorded: {:?}",
        backend.exit_status
    );
    assert!(backend.stderr.contains("Unrecognized option"));
    assert!(backend.stderr.len() <= STDERR_REPORT_BYTES + 16);
    service.stop();
    Ok(())
}

/// Real verification uses a configured decoder only. Movie 5 exercises
/// PCM and movie 7 exercises SAC; normal CI does not require FFmpeg or the
/// game source.
#[test]
#[ignore = "requires LYCORIS_GAME_PATH and LYCORIS_FFMPEG"]
fn configured_backend_decodes_real_movies_5_and_7() -> Result<(), Box<dyn Error>> {
    let game =
        std::env::var_os("LYCORIS_GAME_PATH").ok_or("LYCORIS_GAME_PATH is not configured")?;
    let ffmpeg = std::env::var_os("LYCORIS_FFMPEG").ok_or("LYCORIS_FFMPEG is not configured")?;
    let source: Arc<dyn MovieSourceFactory> = Arc::new(PathMovieSource::new(PathBuf::from(game)));
    for movie_id in [5_u16, 7] {
        // Both locators the application offers: the PATH default and an
        // explicit executable.
        for backend in [
            ExternalMpeg2Backend::search_path(OsString::from("ffmpeg"))?,
            ExternalMpeg2Backend::explicit(PathBuf::from(&ffmpeg))?,
        ] {
            let request =
                MovieStartRequest::new(MovieOwner::Manual, movie_id, Arc::clone(&source), backend);
            let mut service = MovieService::new();
            service.start(request)?;
            let mut video = 0_u64;
            let mut audio = 0_u64;
            let status = drain_movie(
                &mut service,
                Duration::from_secs(600),
                |_| video += 1,
                |_| audio += 1,
            )?;
            assert!(video > 0);
            assert!(audio > 0);
            assert_eq!(status.phase, MoviePhase::Completed);
            let backend = status.backend.ok_or("real runs must record the command")?;
            println!(
                "movie {movie_id}: {} video frame(s), {} audio block(s); {backend}",
                video, audio
            );
        }
    }
    Ok(())
}
