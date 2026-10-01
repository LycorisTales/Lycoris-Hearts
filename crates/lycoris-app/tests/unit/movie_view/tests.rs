use super::*;

#[test]
fn completed_script_movie_releases_picture_and_saved_media_ownership() {
    let mut workspace = MovieWorkspace::default();
    workspace.script_token = Some(crate::movie_service::ScriptOwnerToken {
        session_generation: 1,
        request_serial: 1,
    });
    assert!(workspace.script_picture_pending_or_owned());
    workspace.script_terminal_sent = true;
    assert!(!workspace.script_picture_pending_or_owned());
    assert!(workspace.capture_media_state().unwrap().is_none());
}

#[test]
fn primary_movie_policy_omits_only_admitted_usa_attract_without_decoder_or_paint()
-> Result<(), String> {
    use crate::audio_language::PrimaryMoviePolicy;
    use lycoris_engine::movie::{MovieFeedbackKind, MovieManager, PlayMovieCommand, PlayOutcome};

    for (policy, id, omitted) in [
        (PrimaryMoviePolicy::ActiveSource, 6, false),
        (PrimaryMoviePolicy::OmitUsaAttract, 6, true),
        (PrimaryMoviePolicy::OmitUsaAttract, 7, false),
    ] {
        let mut workspace = MovieWorkspace::default();
        workspace.set_primary_movie_policy(policy);
        let bridge = workspace.bridge();
        let mut manager = MovieManager::default();
        let PlayOutcome::Started { serial } = manager.play(
            41,
            12,
            PlayMovieCommand {
                id,
                x: 0,
                y: 0,
                extra: 0,
            },
            false,
            4,
        ) else {
            return Err("native movie fixture did not accept its request".into());
        };
        let request = manager.take_publication(41, 12, 1.0).requests[0];
        bridge.publish(request)?;
        let settings = AppSettings::default();
        workspace.poll_script_requests_when(&settings, || false);
        assert!(bridge.has_pending_request());
        assert!(bridge.take_feedback().is_none());
        assert!(workspace.service.status().movie_id.is_none());

        workspace.poll_script_requests_when(&settings, || true);
        assert!(!bridge.has_pending_request());
        let feedback = bridge
            .take_feedback()
            .ok_or("native terminal feedback missing")?;
        assert_eq!((feedback.generation, feedback.serial), (12, serial));
        if omitted {
            assert_eq!(feedback.kind, MovieFeedbackKind::Omitted);
            assert_eq!(workspace.script_movie_completion(), Ok(false));
            assert!(workspace.picture_stamp().is_none());
            assert!(!workspace.has_script_owner());
            let status = workspace.service.status();
            assert!(status.movie_id.is_none());
            assert_eq!(status.decoded_frames, 0);
            assert_eq!(status.presented_frames, 0);
            assert_eq!(status.decoded_audio_frames, 0);
            assert_eq!(workspace.media.counters().movie_frames_submitted, 0);
        } else {
            // The fixture has no attached source. Reaching the normal refusal
            // proves active-language movie 6 and every other id still start.
            assert_eq!(feedback.kind, MovieFeedbackKind::StartFailed);
            assert!(
                workspace
                    .script_movie_completion()
                    .unwrap_err()
                    .contains("source is not attached")
            );
        }
        manager.run(42, 1.0, Default::default(), Some(feedback), 4);
        assert!(!manager.state().state_4c);
        assert_eq!(
            manager.state().presented_5c,
            lycoris_engine::movie::MOVIE_FINISHED
        );
    }
    Ok(())
}

#[test]
fn accuracy_halt_waits_for_final_frame_commit_and_rejects_later_frames() {
    let bridge = MovieBridge::default();
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let frame_bridge = bridge.clone();
    let frame = std::thread::spawn(move || {
        frame_bridge.commit_frame_if_running(|| {
            entered_tx.send(()).expect("announce frame commit");
            release_rx.recv().expect("release frame commit");
        })
    });
    entered_rx.recv().expect("frame commit entered");
    let (halted_tx, halted_rx) = std::sync::mpsc::channel();
    let halt_bridge = bridge.clone();
    let halt = std::thread::spawn(move || {
        halt_bridge.halt_for_accuracy().expect("halt movie");
        halted_tx.send(()).expect("announce halt");
    });
    assert!(
        halted_rx.recv_timeout(Duration::from_millis(30)).is_err(),
        "accuracy halt must wait for an in-flight visible frame commit"
    );
    release_tx.send(()).expect("release frame");
    assert!(frame.join().expect("frame thread"));
    halted_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("halt completed");
    halt.join().expect("halt thread");
    assert!(!bridge.commit_frame_if_running(|| panic!("frame committed after halt")));
}

#[test]
fn strict_accuracy_stop_halts_movie_decode_and_audio_before_ui_poll()
-> Result<(), Box<dyn std::error::Error>> {
    let output = crate::media_output::MediaOutput::default();
    let media = output.client();
    let settings = crate::config::AudioSettings {
        enabled: false,
        ..Default::default()
    };
    media.claim_movie(7, &settings)?;
    let bridge = MovieBridge::default();
    let decoder = Arc::new(AtomicBool::new(false));
    bridge.register_accuracy_movie(Arc::clone(&decoder), media.clone(), 7)?;
    bridge.halt_for_accuracy()?;
    assert!(bridge.accuracy_halted());
    assert!(decoder.load(Ordering::Acquire));
    let block = crate::movie_service::MovieAudioBlock {
        epoch: 7,
        codec: crate::movie_service::MovieAudioCodec::Pcm,
        start_sample: 0,
        pts: None,
        source_primed: false,
        frames: vec![[0, 0]].into_boxed_slice(),
    };
    assert_eq!(
        media.submit_movie(&block)?,
        crate::media_output::MovieSubmit::Paused
    );
    bridge.clear_accuracy_movie();
    assert!(
        bridge.accuracy_halted(),
        "clearing ownership cannot resume the stopped session"
    );
    bridge.reset_accuracy_stop();
    assert!(!bridge.accuracy_halted());
    Ok(())
}
use lycoris_core::DiskIndex;
use std::{collections::BTreeMap, error::Error, io};

struct Source {
    files: BTreeMap<DiskIndex, Vec<u8>>,
}

impl AssetSource for Source {
    fn revision(&self) -> io::Result<SourceRevision> {
        Ok(SourceRevision::Folder {
            root: PathBuf::from("synthetic-movie-source"),
            files: Vec::new(),
        })
    }

    fn indices(&self) -> Vec<DiskIndex> {
        self.files.keys().copied().collect()
    }

    fn size(&self, index: DiskIndex) -> io::Result<u64> {
        self.files
            .get(&index)
            .map(|bytes| bytes.len() as u64)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "fixture disk missing"))
    }

    fn read_range(&self, index: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        let bytes = self
            .files
            .get(&index)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "fixture disk missing"))?;
        let start = usize::try_from(offset).map_err(io::Error::other)?;
        let end = offset
            .checked_add(length)
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| io::Error::other("fixture range overflow"))?;
        bytes
            .get(start..end)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "fixture range missing"))
    }
}

#[test]
fn browser_rows_follow_the_addressed_movie_to_toc_mapping() {
    let rows = installed_rows();
    assert_eq!(rows.len(), 10);
    assert_eq!(
        rows.first().map(|row| row.descriptor.disk_index),
        Some(DiskIndex(8))
    );
    assert_eq!(
        rows.get(6).map(|row| row.descriptor.disk_index),
        Some(DiskIndex(14))
    );
    assert_eq!(
        rows.last().map(|row| row.descriptor.disk_index),
        Some(DiskIndex(17))
    );
}

/// The presented-frame line is a *value* this workspace publishes, not
/// paint it puts on the picture. `central` no longer prints it at all: the
/// side HUD, the Movies inspector and the run log read it from here, and
/// fullscreen viewing — which draws none of the three — therefore shows
/// the picture alone.
#[test]
#[allow(clippy::field_reassign_with_default)]
fn the_presented_frame_line_is_published_rather_than_painted() {
    let mut workspace = MovieWorkspace::default();
    assert!(workspace.status_line().is_none());
    assert!(workspace.texture_size().is_none());
    let ctx = egui::Context::default();
    let image = egui::ColorImage::new([640, 448], vec![Color32::BLACK; 640 * 448]);
    workspace.texture =
        Some(ctx.load_texture("lycoris-movie-frame", image, egui::TextureOptions::LINEAR));
    // A texture with no presented index is not a status line.
    assert!(workspace.status_line().is_none());
    workspace.last_frame = Some(256);
    assert_eq!(
        workspace.status_line().as_deref(),
        Some("movie frame 256 · console IPU BT.601 studio-range conversion"),
    );
    // Every shipped movie is 640x448, and the placement reads it rather
    // than assuming it.
    assert_eq!(workspace.texture_size(), Some([640, 448]));
}

#[test]
fn four_three_movie_clips_the_console_overscan_rows() {
    let strips = movie_strips([640, 448], MovieFrameLaw::default());
    assert_eq!(strips.len(), 40);
    assert!((strips[0].destination.left() - 0.0).abs() < f32::EPSILON);
    assert!((strips[39].destination.right() - 1.0).abs() < 1e-6);
    for strip in strips {
        assert!((strip.destination.top() - 0.0).abs() < f32::EPSILON);
        assert!((strip.destination.bottom() - 1.0).abs() < f32::EPSILON);
        assert!((strip.uv.top() * 448.0 - 16.0).abs() < 1e-5);
        assert!((strip.uv.bottom() * 448.0 - 432.0).abs() < 1e-4);
    }
}

#[test]
fn movie_strips_cover_nonstandard_decoded_rasters_without_gaps() {
    for frame in [[320, 240], [322, 242]] {
        for display in [
            lycoris_render::view::DisplayMode::FourThree,
            lycoris_render::view::DisplayMode::SixteenNine,
        ] {
            let strips = movie_strips(frame, MovieFrameLaw::manual(display));
            assert_eq!(strips.len(), 40, "{frame:?} {display:?}");
            assert_eq!(strips.first().unwrap().uv.left(), 0.0);
            assert_eq!(strips.last().unwrap().uv.right(), 1.0);
            for strip in &strips {
                assert!(strip.destination.width() > 0.0 && strip.destination.height() > 0.0);
                assert!(strip.destination.min.x >= 0.0 && strip.destination.max.x <= 1.0);
                assert!(strip.destination.min.y >= 0.0 && strip.destination.max.y <= 1.0);
                assert!(strip.uv.top().abs() < 1e-6);
                assert!((strip.uv.bottom() - 1.0).abs() < 1e-6);
            }
            for adjacent in strips.windows(2) {
                assert!(
                    (adjacent[0].destination.right() - adjacent[1].destination.left()).abs() < 1e-6
                );
                assert!((adjacent[0].uv.right() - adjacent[1].uv.left()).abs() < 1e-6);
            }
        }
    }
    let strips = movie_strips([320, 240], MovieFrameLaw::default());
    assert!((strips.first().unwrap().destination.left() - 0.25).abs() < 1e-6);
    assert!((strips.last().unwrap().destination.right() - 0.75).abs() < 1e-6);
}

#[test]
fn widescreen_movie_zooms_crops_and_uses_the_forty_strip_correction() {
    assert_eq!(WIDE_SCALE_X.to_bits(), 0x3f64_12af);
    assert_eq!(WIDE_SCALE_Y.to_bits(), 0x3f92_b6af);
    assert_eq!(strip_correction(0).to_bits(), 0x3fae_147b);
    assert_eq!(strip_correction(19).to_bits(), 1.0_f32.to_bits());
    assert_eq!(strip_correction(20).to_bits(), 1.0_f32.to_bits());
    assert_eq!(strip_correction(39).to_bits(), 0x3fae_147b);

    let law = MovieFrameLaw::manual(lycoris_render::view::DisplayMode::SixteenNine);
    let strips = movie_strips([640, 448], law);
    assert_eq!(strips.len(), 40);
    assert!((strips[0].destination.left() - 0.0).abs() < f32::EPSILON);
    assert!((strips[39].destination.right() - 1.0).abs() < f32::EPSILON);
    assert!(
        strips[0].uv.left() > 0.0,
        "the warped left edge is scissored"
    );
    assert!(
        strips[39].uv.right() < 1.0,
        "the warped right edge is scissored"
    );

    let source_top = strips[0].uv.top() * 448.0;
    let source_bottom = strips[0].uv.bottom() * 448.0;
    assert!((source_top - 35.55).abs() < 0.02, "source top {source_top}");
    assert!(
        (source_bottom - 398.49).abs() < 0.02,
        "source bottom {source_bottom}"
    );
    assert!(
        strips[1].destination.width() > strips[20].destination.width(),
        "the edge expansion from the engine table must not collapse to one linear quad"
    );
}

/// The Movies and Cutscenes Aspect controls are live viewer controls. A
/// movie request retains its source scale and placement, while the same
/// current display mode selects both the outer canvas and this inner crop.
#[test]
fn changing_display_mode_changes_canvas_and_movie_crop_together() {
    let cached = MovieFrameLaw::from_play(lycoris_engine::movie::MoviePlayRequest {
        id: 7,
        toc_file: 14,
        x: GS_CENTRE as i32,
        y: GS_CENTRE as i32,
        depth: 0x00ff_ffff,
        widescreen: false,
        metadata: lycoris_engine::movie::MovieMetadata::default(),
    });
    let four = movie_strips(
        [640, 448],
        cached.for_display(lycoris_render::view::DisplayMode::FourThree),
    );
    let wide = movie_strips(
        [640, 448],
        cached.for_display(lycoris_render::view::DisplayMode::SixteenNine),
    );
    let back = movie_strips(
        [640, 448],
        cached.for_display(lycoris_render::view::DisplayMode::FourThree),
    );
    assert_eq!(four, back);
    assert!((four[0].uv.top() * 448.0 - 16.0).abs() < 1e-5);
    assert!((wide[0].uv.top() * 448.0 - 35.55).abs() < 0.02);
    assert_ne!(four[1].destination.width(), wide[1].destination.width());
    assert_eq!(cached.centre_x, GS_CENTRE);
    assert_eq!(cached.centre_y, GS_CENTRE);
    assert_eq!(cached.scale_x.to_bits(), 0.9_f32.to_bits());
    assert_eq!(cached.scale_y.to_bits(), 1.0_f32.to_bits());
}

#[test]
fn signed_movie_placement_moves_the_same_clipped_geometry() {
    let play = lycoris_engine::movie::MoviePlayRequest {
        id: 4,
        toc_file: 11,
        x: GS_CENTRE as i32 + 16,
        y: GS_CENTRE as i32 - 8,
        depth: 0x00ff_fff6,
        widescreen: false,
        metadata: lycoris_engine::movie::MovieMetadata::default(),
    };
    let law = MovieFrameLaw::from_play(play);
    assert_eq!(law.centre_x, GS_CENTRE + 16.0);
    assert_eq!(law.centre_y, GS_CENTRE - 8.0);
    assert_eq!(law.scale_x.to_bits(), 0.9_f32.to_bits());
    assert_eq!(law.scale_y.to_bits(), 1.0_f32.to_bits());
    let strips = movie_strips([640, 448], law);
    // A 16-pixel shift clips 17.78 source pixels at scale .9, so the last
    // complete 16-pixel strip is outside and its neighbour is partial.
    assert_eq!(strips.len(), 39);
    assert!((strips[0].destination.left() - 16.0 / 576.0).abs() < 1e-6);
    assert!((strips[38].destination.right() - 1.0).abs() < f32::EPSILON);
    assert!((strips[38].uv.right() - 560.0 / 576.0).abs() < 1e-6);
    assert!((strips[0].uv.top() * 448.0 - 24.0).abs() < 1e-5);
    assert!((strips[0].uv.bottom() * 448.0 - 440.0).abs() < 1e-4);
}

#[test]
#[allow(clippy::field_reassign_with_default)]
fn selection_only_requests_metadata_and_never_creates_playback() {
    let mut workspace = MovieWorkspace::default();
    workspace.selected = Some(7);
    workspace.ensure_selected_metadata();
    assert_eq!(workspace.selected, Some(7));
    assert!(workspace.loader.is_none());
    assert_eq!(
        workspace.selected_row().map(|row| &row.metadata),
        Some(&MovieMetadataState::NotRequested)
    );
    workspace.source = Some(PathBuf::from("synthetic-movie-source"));
    workspace.revision = Some(SourceRevision::Folder {
        root: PathBuf::from("synthetic-movie-source"),
        files: Vec::new(),
    });
    workspace.row_mut(7).unwrap().availability = MovieAvailability::Available { bytes: 2048 };
    assert!(workspace.identity.is_none());
    workspace.ensure_selected_metadata();
    assert!(
        workspace.loader.is_some(),
        "identity is not required to request metadata"
    );
    assert_eq!(
        workspace.selected_row().map(|row| &row.metadata),
        Some(&MovieMetadataState::Loading)
    );
    assert_eq!(workspace.service.status().phase, MoviePhase::Idle);
}

#[test]
fn catalog_marks_empty_and_missing_movies_unavailable_without_source_identity() {
    let source = Source {
        files: BTreeMap::from([(DiskIndex(8), vec![0; 16]), (DiskIndex(9), Vec::new())]),
    };
    let catalog = scan_catalog(
        &source,
        Path::new("synthetic-movie-source"),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(catalog.identity.is_err());
    assert_eq!(
        catalog.rows[0],
        (1, MovieAvailability::Available { bytes: 16 })
    );
    assert!(
        catalog.rows[1..]
            .iter()
            .all(|(_, row)| *row == MovieAvailability::Missing)
    );
    assert_eq!(MovieAvailability::Available { bytes: 0 }.bytes(), None);
}

/// A synthetic MPEG program stream containing only headers needed by the
/// inspector. It contains no game bytes or executable identity.
fn synthetic_movie() -> Result<Vec<u8>, Box<dyn Error>> {
    fn pes(stream_id: u8, payload: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0, 0, 1, stream_id];
        bytes.extend_from_slice(&((3 + payload.len()) as u16).to_be_bytes());
        bytes.extend_from_slice(&[0x80, 0, 0]);
        bytes.extend_from_slice(payload);
        bytes
    }
    let mut bytes = vec![0, 0, 1, 0xba, 0x44, 0, 4, 0, 4, 1, 1, 0x27, 3, 0xf8];
    // Sequence header: 320x240, square aspect, 25 fps.
    bytes.extend(pes(0xe0, &[0, 0, 1, 0xb3, 0x14, 0, 0xf0, 0x13]));
    bytes.extend(pes(0xbd, &[0xff, 0x90, 0, 0, 1, 2]));
    let padding = 2048 - bytes.len() - 6;
    bytes.extend_from_slice(&[0, 0, 1, 0xbe]);
    bytes.extend_from_slice(&(padding as u16).to_be_bytes());
    bytes.resize(2048, 0);

    // Derive the reversible mask through the cipher API, rather than keeping
    // another copy of its key schedule in the fixture.
    let mut masks = vec![0; bytes.len()];
    lycoris_movie::MovieCipher::new(MOVIE_CIPHER_KEY).decrypt_aligned_in_place(0, &mut masks)?;
    for (index, (plain, mask)) in bytes
        .chunks_exact_mut(8)
        .zip(masks.chunks_exact(8))
        .enumerate()
    {
        let bias = 57 + ((index as u64 / 8) & 31);
        let mask = u64::from_le_bytes(mask.try_into().unwrap()).wrapping_add(bias);
        let encrypted = u64::from_le_bytes(plain.try_into().unwrap()).wrapping_add(bias) ^ mask;
        plain.copy_from_slice(&encrypted.to_le_bytes());
    }
    Ok(bytes)
}

#[test]
fn movie_metadata_depends_on_stream_headers_without_source_identity() -> Result<(), Box<dyn Error>>
{
    let bytes = synthetic_movie()?;
    let source = Source {
        files: BTreeMap::from([(DiskIndex(8), bytes)]),
    };
    let cancel = AtomicBool::new(false);
    let catalog = scan_catalog(&source, Path::new("synthetic-movie-source"), &cancel)?;
    assert!(catalog.identity.is_err());
    let descriptor = installed_rows()[0].descriptor;
    let metadata = scan_metadata(
        &source,
        &catalog.revision,
        descriptor,
        source.size(DiskIndex(8))?,
        &cancel,
    )?;
    assert_eq!((metadata.width, metadata.height), (320, 240));
    assert_eq!(
        metadata.frame_rate,
        FrameRate {
            numerator: 25,
            denominator: 1
        }
    );
    assert_eq!(metadata.audio, MovieAudioKind::Pcm);
    assert_eq!(metadata.scanned_bytes, 2048);
    let cancelled = AtomicBool::new(true);
    assert!(
        scan_metadata(&source, &catalog.revision, descriptor, 2048, &cancelled)
            .unwrap_err()
            .contains("cancelled")
    );
    assert!(
        scan_metadata(&source, &catalog.revision, descriptor, 0, &cancel)
            .unwrap_err()
            .contains("unavailable")
    );
    let changed = SourceRevision::Folder {
        root: PathBuf::from("changed-source"),
        files: Vec::new(),
    };
    assert!(
        scan_metadata(&source, &changed, descriptor, 2048, &cancel)
            .unwrap_err()
            .contains("source changed")
    );
    Ok(())
}

#[test]
fn metadata_read_bound_is_chunked_below_the_source_limit() {
    let requests = [
        metadata_read_length(1),
        metadata_read_length(METADATA_CHUNK_BYTES),
        metadata_read_length(DEFAULT_READ_LIMIT),
    ];
    assert_eq!(requests, [1, METADATA_CHUNK_BYTES, METADATA_CHUNK_BYTES]);
    assert_eq!(METADATA_SCAN_BYTES / requests[1], 32);
}

#[test]
fn movie_backend_defaults_to_the_hosts_path_and_rejects_a_missing_explicit_file() {
    assert_eq!(
        MovieDecoderSetting::default(),
        MovieDecoderSetting::SearchPath("ffmpeg".to_owned())
    );
    assert!(
        configured_backend(&MovieDecoderSetting::Explicit(PathBuf::from(
            "missing-lycoris-movie-decoder.exe"
        )))
        .is_err()
    );
}

/// The movie clock tracks the endpoint's rate and rejects its step.
///
/// A device that renders in 480-frame callbacks while the presenter samples
/// every 800 frames of timeline is the case that made a correct movie look
/// irregular. The filter must: start on the first observation; follow a
/// perfectly regular endpoint exactly; stay inside a fraction of one
/// callback of the truth while the observation steps; never run backwards;
/// and resynchronise on a real discontinuity rather than crawl to it.
#[test]
fn the_movie_clock_tracks_the_endpoint_rate_and_rejects_its_callback_step() {
    const RATE: f64 = 48_000.0;
    const PASS: f64 = 1.0 / 60.0;
    // Two pictures at 30 fps, the presenter's own tolerance.
    const TOLERANCE: f64 = 2.0 * RATE / 30.0;

    assert_eq!(
        MovieClockFilter::step(None, 0.0, 12_345.0, RATE, TOLERANCE),
        12_345.0,
        "the first observation is taken as it stands"
    );

    // A perfectly regular endpoint is followed exactly.
    let mut position = 0.0;
    for pass in 1..=600 {
        let truth = f64::from(pass) * PASS * RATE;
        position = MovieClockFilter::step(Some(position), PASS, truth, RATE, TOLERANCE);
        assert!(
            (position - truth).abs() < 1.0,
            "pass {pass}: {position} vs {truth}"
        );
    }

    // A stepped observation: the device renders 480 frames at a time, so
    // what the presenter reads is the truth floored to a callback.
    let mut position = 0.0;
    let mut previous = 0.0;
    let mut worst: f64 = 0.0;
    for pass in 1..=600 {
        let truth = f64::from(pass) * PASS * RATE;
        let observed = (truth / 480.0).floor() * 480.0;
        position = MovieClockFilter::step(Some(position), PASS, observed, RATE, TOLERANCE);
        assert!(position >= previous, "pass {pass} ran backwards");
        previous = position;
        if pass > 120 {
            worst = worst.max((position - truth).abs());
        }
    }
    assert!(
        worst < 480.0,
        "the tracked position stayed within one callback of the truth: {worst}"
    );

    // A discontinuity past the tolerance is taken, not crawled to.
    let jumped = MovieClockFilter::step(Some(100_000.0), PASS, 5_000.0, RATE, TOLERANCE);
    assert_eq!(jumped, 5_000.0);
    let far = MovieClockFilter::step(Some(0.0), PASS, 400_000.0, RATE, TOLERANCE);
    assert_eq!(far, 400_000.0);
}

/// A 30 fps movie on a 60 Hz display shows one picture every second pass.
///
/// The due instants then land on the passes themselves, so without the
/// half-pass lead a few milliseconds of jitter in *when* a pass reads the
/// clock decides whether the picture waits another refresh — and the
/// cadence becomes 16.7 / 33.3 / 50 ms instead of 33.3 ms. This drives the
/// whole rule with a jittering sampler and asserts the cadence that comes
/// out, first without the lead (to show the fault is real) and then with
/// it.
#[test]
fn a_movie_due_on_every_second_pass_is_shown_on_every_second_pass() {
    const RATE: f64 = 48_000.0;
    const FPS: f64 = 30.0;
    const PASS: f64 = 1.0 / 60.0;
    const TOLERANCE: f64 = 2.0 * RATE / FPS;

    /// Drive the real gate over 600 passes of a 60 Hz display whose read
    /// instant wanders by a few milliseconds, against an endpoint counter
    /// that steps one 480-frame callback at a time, with the whole audio
    /// timeline offset by `phase` seconds. Returns the passes between
    /// consecutive shown pictures, after the first second.
    fn cadence(phase: f64, locked: bool) -> Vec<usize> {
        let jitter = [0.0035_f64, -0.0021, 0.0009, -0.0038, 0.0026, -0.0007];
        let mut filter = MovieClockFilter::default();
        let mut position: Option<f64> = None;
        let mut shown: Option<u64> = None;
        let mut shown_at = 0.0_f64;
        let mut gaps = Vec::new();
        let mut since = 0_usize;
        for pass in 0..600_usize {
            let at =
                f64::from(u32::try_from(pass).unwrap_or(0)) * PASS + jitter[pass % jitter.len()];
            let elapsed = if pass == 0 { 0.0 } else { PASS };
            if elapsed > 0.0 {
                filter.pass_period = if filter.pass_period > 0.0 {
                    filter.pass_period + (elapsed - filter.pass_period) * PASS_PERIOD_WEIGHT
                } else {
                    elapsed
                };
            }
            let observed = (((at + phase).max(0.0) * RATE) / 480.0).floor() * 480.0;
            let filtered = MovieClockFilter::step(position, elapsed, observed, RATE, TOLERANCE);
            position = Some(filtered);
            let lead = filter.presentation_lead_samples(RATE);
            let gate = PictureGate {
                has_sequence: true,
                has_clock: true,
                audio_target: Some(((filtered + lead) * FPS / RATE).floor() as u64),
                cadence_due: !locked
                    || shown.is_none()
                    || at - shown_at >= 1.0 / FPS - 0.5 * filter.pass_period_seconds(),
                ..PictureGate::default()
            };
            since += 1;
            if gate.eligible(shown, 0) {
                shown = Some(shown.map_or(0, |last| last + 1));
                shown_at = at;
                if pass > 60 {
                    gaps.push(since);
                }
                since = 0;
            }
        }
        gaps
    }

    // Every phase of the audio timeline against the display grid, in
    // sixteenths of a picture. Unlocked, at least one of them must show the
    // fault; locked, none of them may.
    let mut unlocked_faults = 0;
    for step in 0..16 {
        let phase = f64::from(step) / 16.0 / FPS;
        if cadence(phase, false).iter().any(|gap| *gap != 2) {
            unlocked_faults += 1;
        }
        let locked = cadence(phase, true);
        assert!(
            locked.iter().all(|gap| *gap == 2),
            "phase {step}/16: every picture should be shown exactly two \
             passes after the last: {locked:?}"
        );
    }
    assert!(
        unlocked_faults > 0,
        "the sampling-phase fault the lock corrects must be reproducible"
    );
}

/// The presenter takes every picture the movie clock has already passed,
/// bounded by the two ready slots, and never more than one on the wall
/// clock. This is the rule that stopped presentation throttling the
/// decoder — and, through the one source worker, the audio.
#[test]
fn the_movie_clock_decides_how_many_ready_pictures_a_pass_consumes() {
    // Four frames behind picture 9: take 10, take 11 in the same pass
    // (discarding 10), and stop — leaving exactly the tolerated lag rather
    // than skipping every picture the clock has passed.
    let behind = PictureGate {
        has_sequence: true,
        has_clock: true,
        audio_target: Some(13),
        cadence_due: true,
        ..PictureGate::default()
    };
    assert!(behind.eligible(Some(9), 0));
    assert!(behind.eligible(Some(10), 1));
    assert!(!behind.eligible(Some(11), 2));
    assert!(behind.eligible(None, 0));
    // A lag inside the tolerance takes exactly one picture per pass, so
    // every picture reaches the texture.
    for lag in 1..=MAX_PICTURE_LAG_FRAMES {
        let tolerated = PictureGate {
            audio_target: Some(9 + lag),
            ..behind
        };
        assert!(tolerated.eligible(Some(8), 0), "lag {lag}");
        assert!(!tolerated.eligible(Some(9), 1), "lag {lag}");
    }
    // The display phase lock. One picture due but the previous one shown
    // less than a picture period ago: wait for the pass nearest its due
    // time. More than one due: a real backlog, taken at once.
    let early = PictureGate {
        cadence_due: false,
        ..behind
    };
    assert!(!early.eligible(Some(12), 0), "one due, but too soon");
    assert!(early.eligible(Some(11), 0), "a backlog is never held back");
    assert!(early.eligible(None, 0), "the first picture never waits");

    let primed = PictureGate {
        has_sequence: true,
        has_clock: true,
        audio_target: None,
        ..PictureGate::default()
    };
    assert!(primed.eligible(None, 0));
    assert!(!primed.eligible(Some(0), 1));

    let no_endpoint = PictureGate {
        has_sequence: true,
        wall_due: true,
        ..PictureGate::default()
    };
    assert!(no_endpoint.eligible(Some(4), 0));
    assert!(!no_endpoint.eligible(Some(4), 1));
    let quiet = PictureGate {
        has_sequence: true,
        wall_due: false,
        ..PictureGate::default()
    };
    assert!(!quiet.eligible(Some(4), 0));

    let draining = PictureGate {
        drain_due: true,
        wall_due: true,
        ..PictureGate::default()
    };
    assert!(draining.eligible(Some(400), 0));
    assert!(!draining.eligible(Some(400), 1));
    assert!(
        !PictureGate {
            wall_due: false,
            ..draining
        }
        .eligible(Some(400), 0),
        "poll frequency cannot accelerate pictures after the audio fence"
    );
}

/// The conversion moved to the decoder's own output thread; the numbers it
/// produces did not. Same vectors, same expected pixels.
#[test]
fn console_ipu_yuv_conversion_is_typed_and_bounded() -> Result<(), String> {
    let planes = [16, 235, 16, 235, 128, 128];
    let pixels = crate::movie_service::yuv420_bt601_limited(&planes, 2, 2)?;
    assert_eq!(pixels.len(), 4);
    assert_eq!(pixels[0], egui::Color32::BLACK);
    assert_eq!(pixels[1], egui::Color32::WHITE);
    assert!(crate::movie_service::yuv420_bt601_limited(&planes, 2, 4).is_err());
    for (y, cb, cr, expected) in [
        (81, 90, 240, egui::Color32::from_rgb(254, 0, 0)),
        (145, 54, 34, egui::Color32::from_rgb(0, 255, 1)),
        (41, 240, 110, egui::Color32::from_rgb(0, 0, 255)),
    ] {
        let colour = [y, y, y, y, cb, cr];
        assert_eq!(
            crate::movie_service::yuv420_bt601_limited(&colour, 2, 2)?[0],
            expected
        );
    }
    Ok(())
}

/// The host token is the exact generation/serial pair emitted by the
/// engine movie manager; stale feedback is rejected there. This bridge
/// test proves the app does not reinterpret either half.
#[test]
fn script_bridge_preserves_movie_ownership_token() -> Result<(), String> {
    let bridge = MovieBridge::default();
    let request = lycoris_engine::movie::MovieRequestRecord {
        tick: 7,
        generation: 9,
        serial: 11,
        kind: lycoris_engine::movie::MovieRequestKind::Stop {
            reason: lycoris_engine::movie::MovieStopReason::Script,
        },
    };
    assert!(!bridge.has_pending_request());
    bridge.publish(request)?;
    assert!(
        bridge.has_pending_request(),
        "a queued takeover bypasses scene pacing before the host UI polls"
    );
    assert_eq!(bridge.take_request(), Some(request));
    assert!(!bridge.has_pending_request());
    let feedback = lycoris_engine::movie::MovieFeedback {
        generation: 9,
        serial: 11,
        kind: lycoris_engine::movie::MovieFeedbackKind::Presented { frames: 3 },
    };
    bridge.feedback(feedback)?;
    assert_eq!(bridge.take_feedback(), Some(feedback));
    for _ in 0..SCRIPT_MOVIE_DEPTH {
        bridge.publish(request)?;
    }
    assert!(bridge.publish(request).is_err());
    for _ in 0..SCRIPT_MOVIE_DEPTH {
        assert_eq!(bridge.take_request(), Some(request));
    }
    assert!(
        !bridge.has_pending_request(),
        "a refused full-queue request cannot leave admission permanently bypassed"
    );
    Ok(())
}

/// Decoder completion cannot bypass a still-running audio clock. Movie 5
/// has 151 pictures, so its last picture still needs authored-rate pacing
/// if its PTS is beyond the physical audio EOF fence.
#[test]
fn natural_completion_drains_every_decoded_video_picture() {
    assert!(final_video_drain_due(MoviePhase::Draining, 151, 150, true));
    assert!(!final_video_drain_due(
        MoviePhase::Draining,
        151,
        150,
        false
    ));
    assert!(!final_video_drain_due(MoviePhase::Draining, 151, 151, true));
    assert!(!final_video_drain_due(MoviePhase::Playing, 151, 150, true));
    assert!(!final_video_drain_due(
        MoviePhase::Completed,
        151,
        150,
        true
    ));
    assert!(audio_finish_due(MoviePhase::Draining, false));
    assert!(!audio_finish_due(MoviePhase::Draining, true));
}

#[test]
fn natural_end_requires_current_final_picture_paint_ack() {
    let first = (1948, egui::TextureId::Managed(1));
    let last = (1949, egui::TextureId::Managed(1));
    assert!(!final_picture_painted(Some(last), Some(first)));
    assert!(!final_picture_painted(Some(last), None));
    assert!(final_picture_painted(Some(last), Some(last)));
    assert!(!final_picture_painted(
        Some((1949, egui::TextureId::Managed(2))),
        Some(last)
    ));
    assert!(final_picture_painted(None, None));
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH pointing to source assets"]
fn source_catalog_and_available_movie_metadata_use_bounded_asset_reads()
-> Result<(), Box<dyn Error>> {
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or("LYCORIS_GAME_PATH is not configured")?;
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let cancel = AtomicBool::new(false);
    let catalog = scan_catalog(source.as_ref(), &path, &cancel)?;
    let mut available = 0;
    for (movie_id, availability) in &catalog.rows {
        let descriptor = match resolve_movie(*movie_id)? {
            MovieSelection::File(descriptor) => descriptor,
            MovieSelection::NoOp => return Err("catalog movie resolved as no-op".into()),
        };
        let bytes = source.size(descriptor.disk_index).unwrap_or(0);
        if bytes == 0 {
            assert_eq!(*availability, MovieAvailability::Missing);
            continue;
        }
        available += 1;
        assert_eq!(*availability, MovieAvailability::Available { bytes });
        let metadata = scan_metadata(
            source.as_ref(),
            &catalog.revision,
            descriptor,
            bytes,
            &cancel,
        )?;
        assert!(metadata.width > 0 && metadata.height > 0);
        assert!(metadata.frame_rate.numerator > 0 && metadata.frame_rate.denominator > 0);
        assert!(metadata.scanned_bytes <= bytes.min(METADATA_SCAN_BYTES));
        println!(
            "movie {movie_id}: {}x{} rate={} audio={:?}",
            metadata.width,
            metadata.height,
            frame_rate_label(metadata.frame_rate),
            metadata.audio
        );
    }
    assert!(available > 0, "source has no available movies");
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH and LYCORIS_FFMPEG"]
fn all_available_source_movies_reach_video_and_the_streams_audio_family()
-> Result<(), Box<dyn Error>> {
    let game = PathBuf::from(
        std::env::var_os("LYCORIS_GAME_PATH").ok_or("LYCORIS_GAME_PATH is not configured")?,
    );
    let ffmpeg = PathBuf::from(
        std::env::var_os("LYCORIS_FFMPEG").ok_or("LYCORIS_FFMPEG is not configured")?,
    );
    let assets = open_source(&game, DEFAULT_READ_LIMIT)?;
    let cancel = AtomicBool::new(false);
    let catalog = scan_catalog(assets.as_ref(), &game, &cancel)?;
    let available: Vec<_> = catalog
        .rows
        .iter()
        .filter_map(|(id, row)| row.bytes().map(|bytes| (*id, bytes)))
        .collect();
    assert!(!available.is_empty(), "source has no available movies");
    for (movie_id, bytes) in available {
        let MovieSelection::File(descriptor) = resolve_movie(movie_id)? else {
            return Err("catalog movie resolved as no-op".into());
        };
        let metadata = scan_metadata(
            assets.as_ref(),
            &catalog.revision,
            descriptor,
            bytes,
            &cancel,
        )?;
        let source: Arc<dyn crate::movie_service::MovieSourceFactory> =
            Arc::new(PathMovieSource::new(game.clone()));
        let mut service = MovieService::new();
        service.start(MovieStartRequest::new(
            MovieOwner::Manual,
            movie_id,
            source,
            ExternalMpeg2Backend::explicit(ffmpeg.clone())?,
        ))?;
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut video = 0_usize;
        let mut audio = 0_usize;
        let mut family = None;
        loop {
            while service.try_next_video().is_some() {
                video += 1;
            }
            while let Some(block) = service.try_next_audio() {
                audio += block.frames.len();
                family = Some(block.codec);
            }
            let status = service.status();
            if video >= 10 && audio != 0 {
                break;
            }
            if status.phase == MoviePhase::Failed {
                return Err(format!("movie {movie_id} failed: {:?}", status.failure).into());
            }
            if Instant::now() >= deadline {
                return Err(format!("movie {movie_id} timed out").into());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(
            family,
            Some(match metadata.audio {
                MovieAudioKind::Pcm => crate::movie_service::MovieAudioCodec::Pcm,
                MovieAudioKind::Sac => crate::movie_service::MovieAudioCodec::Sac,
            }),
            "movie {movie_id}"
        );
        let status = service.status();
        let sequence = status.sequence.ok_or("movie has no MPEG sequence")?;
        assert_eq!(
            (sequence.width, sequence.height),
            (metadata.width, metadata.height)
        );
        assert_eq!(sequence.frame_rate, metadata.frame_rate);
        // Block counters cannot distinguish decoded music from digital silence.
        // Check the output amplitude for both codec families.
        assert!(
            !status.audio_level.silent(),
            "movie {movie_id} decoded {} block(s) and every sample is zero",
            status.audio_level.blocks
        );
        println!(
            "movie {movie_id}: rate={}/{} audio={family:?} video={video} audio_frames={audio} phase={:?} level={}",
            sequence.frame_rate.numerator,
            sequence.frame_rate.denominator,
            status.phase,
            status.audio_level
        );
        service.stop();
    }
    let Some((missing_id, _)) = catalog
        .rows
        .iter()
        .find(|(_, row)| *row == MovieAvailability::Missing)
    else {
        return Ok(());
    };
    let source: Arc<dyn crate::movie_service::MovieSourceFactory> =
        Arc::new(PathMovieSource::new(game));
    let mut missing = MovieService::new();
    missing.start(MovieStartRequest::new(
        MovieOwner::Manual,
        *missing_id,
        source,
        ExternalMpeg2Backend::explicit(ffmpeg)?,
    ))?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let status = missing.status();
        if status.phase == MoviePhase::Failed {
            assert!(status.failure.is_some());
            break;
        }
        if Instant::now() >= deadline {
            return Err(format!("unavailable movie {missing_id} did not report a failure").into());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    Ok(())
}
