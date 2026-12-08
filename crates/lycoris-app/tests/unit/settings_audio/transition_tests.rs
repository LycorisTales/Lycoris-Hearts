/// The title plays its cue and reaches Settings twenty-two ticks later on the
/// same lane. Settings continues that lane's clock: nothing is queued again,
/// published out of order or late, and the lane drains with no lost frame.
#[test]
fn new_game_immediate_back_keeps_the_title_lane_without_replaying_its_cue() -> io::Result<()> {
    const PREFIX_TICKS: u64 = 22;
    let mut cue = menu_audio_publication(1, false, false, vec![MenuSound::Confirm]);
    let AudioRequestKind::SePlay { params, .. } = &mut cue.requests[0].kind else {
        unreachable!()
    };
    params.p6 = 127; // Authored title cue volume, distinct from Camp112.
    assert_eq!(cue.camp_settings_opening_order, None);
    let (lane, pcm) = captured_lane()?;
    let sender = lane.sender().unwrap();
    let mut pacer = TickPacer::new(Duration::from_nanos(16_666_667));
    for tick in 0..PREFIX_TICKS {
        let publication = if tick == 1 {
            cue.clone()
        } else {
            menu_audio_publication(tick, false, false, Vec::new())
        };
        sender.publish(&publication)?;
        pacer.wait();
    }
    let mut settings = SettingsAudio::from_title_audio(lane, Path::new("unused-source"))?;
    assert!(
        settings.sounds.is_empty(),
        "the title cue must never be queued again"
    );
    settings.close();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !settings.is_drained() {
        assert!(
            Instant::now() < deadline,
            "retained title audio did not drain"
        );
        settings.tick()?;
        pacer.wait();
    }
    let menu_ticks = settings.tick;
    settings.finish();
    let report = settings.lane.test_service_report().unwrap();
    assert_eq!(report.totals.missing_frames, 0);
    assert_eq!(report.diagnostics.snapshot_restores, 0);
    assert_eq!(report.final_generation, 1);
    assert_eq!(report.diagnostics.late_se, 0);
    assert_eq!(report.final_positions.tick, PREFIX_TICKS + menu_ticks);
    let publication = settings.lane.status().publication;
    assert_eq!(publication.out_of_order, 0);
    assert_eq!(publication.requests_published, 1);
    assert_eq!(
        pcm.lock().unwrap().len() as u64,
        report.totals.rendered_frames
    );
    Ok(())
}
