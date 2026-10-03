use super::*;

fn context(runtime_epoch: u64, playback_epoch: u64, tick: u64, frame: u64) -> BoundaryContext {
    BoundaryContext {
        runtime_epoch: Some(runtime_epoch),
        playback_epoch: Some(playback_epoch),
        field_generation: 2,
        tick: Some(tick),
        map: Some(740),
        map_tick: Some(tick),
        presented_frame: Some(frame),
    }
}

fn surface() -> frame_surface::PresentedSurfaceImage {
    frame_surface::PresentedSurfaceImage {
        width: 1,
        height: 1,
        rgba: vec![12, 34, 56, 255],
        presented_at: Instant::now(),
    }
}

fn native_moment(runtime_epoch: u64, playback_epoch: u64) -> PresentedMoment {
    PresentedMoment {
        context: context(runtime_epoch, playback_epoch, 56, 104),
        frame: 104,
        picture_tick: Some(54),
        movie_frame: None,
        picture_kind: "native".into(),
        native_picture_epoch: Some(playback_epoch),
    }
}

#[test]
fn later_presented_png_keeps_its_own_picture_tick_boundary_and_frame() -> Result<(), String> {
    let requested = context(3, 11, 50, 100);
    let image = presented_screenshot(&requested, surface(), native_moment(3, 11), 1234)?;
    assert_eq!(image.presented_frame, 104);
    assert_eq!(image.presented_context.tick, Some(56));
    assert_eq!(image.presented_context.map_tick, Some(56));
    assert_eq!(image.picture_tick, Some(54));
    assert_eq!(image.presented_elapsed_ms, 1234);
    assert_eq!(image.rgba, [12, 34, 56, 255]);
    assert_eq!(requested.tick, Some(50));
    Ok(())
}

#[test]
fn runtime_replacement_transport_reset_and_stale_native_picture_refuse_png() {
    let requested = context(3, 11, 50, 100);
    assert!(presented_screenshot(&requested, surface(), native_moment(4, 11), 1234).is_err());
    assert!(presented_screenshot(&requested, surface(), native_moment(3, 12), 1234).is_err());
    let mut stale = native_moment(3, 11);
    stale.native_picture_epoch = Some(10);
    assert!(presented_screenshot(&requested, surface(), stale, 1234).is_err());
    let mut field_replaced = native_moment(3, 11);
    field_replaced.context.field_generation = 3;
    assert!(presented_screenshot(&requested, surface(), field_replaced, 1234).is_err());
}

#[test]
fn movie_png_records_presented_movie_frame_without_inventing_native_tick() -> Result<(), String> {
    let requested = context(3, 11, 50, 100);
    let mut moment = native_moment(3, 11);
    moment.picture_tick = None;
    moment.movie_frame = Some(144);
    moment.picture_kind = "movie".into();
    moment.native_picture_epoch = None;
    let image = presented_screenshot(&requested, surface(), moment, 1234)?;
    assert_eq!(image.movie_frame, Some(144));
    assert_eq!(image.picture_tick, None);
    assert_eq!(image.presented_context.tick, Some(56));
    assert_eq!(image.picture_kind, "movie");
    Ok(())
}

#[test]
fn readback_failure_remains_specific_and_does_not_claim_a_saved_png() {
    let mut io = PlaytestIo::new(
        Some(PathBuf::from("unused-test-root")),
        false,
        vec![],
        vec![],
    );
    io.pending_screenshots.push_back(PendingScreenshot {
        request: ScreenshotRequest {
            mark_id: 7,
            path: PathBuf::from("unused-test-root/mark-7.png"),
            max_bytes: 1024,
            requested_elapsed_ms: 1200,
            requested_context: context(3, 11, 50, 100),
        },
        queued_at: Instant::now(),
        readback_queued: true,
        completion: None,
    });
    record_presented_frame(
        &mut io,
        Some((7, Err("GPU mapping was refused".into()))),
        native_moment(3, 11),
    );
    assert_eq!(
        io.pending_screenshots
            .front()
            .unwrap()
            .completion
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap_err(),
        "GPU mapping was refused"
    );
}

#[test]
fn failed_paint_before_presentation_cannot_count_or_complete_a_screenshot() {
    let mut io = pending_screenshot_io();
    let mut prior = native_moment(3, 11);
    prior.frame = 103;
    prior.picture_tick = Some(53);
    record_presented_frame(&mut io, None, prior);
    let mut frames = 103;
    let error = finish_surface_paint(
        &mut io,
        &mut frames,
        false,
        Some((7, Err("Readback allocation failed".into()))),
        native_moment(3, 11),
        Err("Graphics device lost before submit".into()),
    )
    .unwrap_err();
    assert_eq!(error, "Graphics device lost before submit");
    assert_eq!(frames, 103);
    let last = io.last_presented.as_ref().unwrap();
    assert_eq!((last.frame, last.picture_tick), (103, Some(53)));
    assert!(io.pending_screenshots.front().unwrap().completion.is_none());
}

#[test]
fn failed_paint_after_presentation_keeps_one_frame_and_the_readback_error() {
    for manual_capture in [false, true] {
        let mut io = pending_screenshot_io();
        let mut frames = 103;
        let error = finish_surface_paint(
            &mut io,
            &mut frames,
            true,
            manual_capture.then(|| (7, Err("GPU mapping was refused".into()))),
            native_moment(3, 11),
            Err("Graphics device lost during readback".into()),
        )
        .unwrap_err();
        assert_eq!(error, "Graphics device lost during readback");
        assert_eq!(frames, 104);
        let last = io.last_presented.as_ref().unwrap();
        assert_eq!((last.frame, last.picture_tick), (104, Some(54)));
        let completion = &io.pending_screenshots.front().unwrap().completion;
        if manual_capture {
            assert_eq!(
                completion.as_ref().unwrap().as_ref().unwrap_err(),
                "GPU mapping was refused"
            );
        } else {
            assert!(completion.is_none());
        }
    }
}

fn pending_screenshot_io() -> PlaytestIo {
    let mut io = PlaytestIo::new(
        Some(PathBuf::from("unused-test-root")),
        false,
        vec![],
        vec![],
    );
    io.pending_screenshots.push_back(PendingScreenshot {
        request: ScreenshotRequest {
            mark_id: 7,
            path: PathBuf::from("unused-test-root/mark-7.png"),
            max_bytes: 1024,
            requested_elapsed_ms: 1200,
            requested_context: context(3, 11, 50, 100),
        },
        queued_at: Instant::now(),
        readback_queued: true,
        completion: None,
    });
    io
}

#[test]
fn verification_marks_require_recording_and_use_independent_movie_frames() {
    assert!(Args::try_parse_from(["game", "--playtest-mark-ticks", "600"]).is_err());
    let args = Args::try_parse_from([
        "game",
        "--playtest",
        "--playtest-mark-ticks",
        "620,600,620",
        "--playtest-mark-movie-frames",
        "144,120,144",
    ])
    .expect("verification playtest options");
    let io = PlaytestIo::new(
        None,
        args.playtest,
        args.playtest_mark_ticks,
        args.playtest_mark_movie_frames,
    );
    assert_eq!(io.mark_ticks, [600, 620]);
    assert_eq!(io.mark_movie_frames, [120, 144]);
}

#[test]
fn immediate_stop_waits_for_mark_durability_and_worker_completion_receipts() {
    let mut io = PlaytestIo::new(
        Some(PathBuf::from("unused-test-root")),
        false,
        vec![],
        vec![],
    );
    assert!(io.shutdown_ready(0, false));
    // The producer received an ID, but the worker has not emitted durability yet.
    io.inflight_manual_marks.insert(7);
    assert!(!io.shutdown_ready(0, false));
    io.inflight_manual_marks.remove(&7);
    // The host sent a state result, but its worker receipt is still outstanding.
    assert!(!io.shutdown_ready(1, false));
    assert!(!io.shutdown_ready(0, true));
    assert!(io.shutdown_ready(0, false));
    io.last_message = Some("Playtest complete".into());
    io.notice("Mark #7 PNG failed: no presented window frame before stop".into());
    assert!(io.notice_text().contains("Mark #7 PNG failed"));
}
