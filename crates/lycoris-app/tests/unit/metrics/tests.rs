use super::*;

fn rows(count: usize) -> Vec<(i64, f64, f64, f64, f64)> {
    (1..=count as i64).map(|i| (i, 1., 2., 3., 6.)).collect()
}

#[test]
fn percentile_matches_numpy_linear_interpolation() {
    assert_eq!(percentile(&[10.0, 20.0], 0.95), Some(19.5));
    assert_eq!(percentile(&[12.0], 0.95), Some(12.0));
    assert_eq!(percentile(&[], 0.95), None);
    let mut totals = vec![6.0; 19];
    totals.extend([10.0, 20.0]);
    assert_eq!(percentile(&totals, 0.95), Some(10.0));
}

#[test]
fn swap_accounting_matches_the_legacy_counters() {
    // test_playback_metrics.py::test_swap_accounting, verbatim.
    let mut counts = PictureCounters::default();
    for tick in [-1, 0, 0, 1, 4, 4, 3] {
        counts.swapped(tick);
    }
    assert_eq!(
        (
            counts.swaps,
            counts.duplicates,
            counts.skipped,
            counts.regressions
        ),
        (6, 2, 2, 1)
    );
    // The new counter is separate and untouched by tick-tagged swaps.
    assert_eq!(counts.redraws, 0);
    counts.redraw();
    assert_eq!((counts.redraws, counts.swaps), (1, 6));
    assert_eq!(counts.last_tick(), Some(3));
}

#[test]
fn tick_join_and_sum_before_percentile() -> Result<(), String> {
    let report = correlated_cpu_report(
        &[0, 1, 2],
        &[0., 0.001, 0.002],
        &[None, Some(1.), Some(4.)],
        &[(2, Some(1.)), (1, Some(4.))],
        0,
        true,
        COMBINED_BUDGET_MS,
    )?;
    assert_eq!(
        report
            .rows
            .iter()
            .map(|row| row.total_ms)
            .collect::<Vec<_>>(),
        vec![6., 6.]
    );
    assert_eq!(report.p95_ms, Some(6.));
    assert!(report.passed);
    Ok(())
}

/// One refusal case: tick tags, per-interval picture cost, Run rows, and
/// the refusal the join must record for them.
type RefusalCase = (
    &'static [i64],
    &'static [Option<f64>],
    &'static [(i64, Option<f64>)],
    Rejection,
);

#[test]
fn incomplete_or_uncalibrated_cannot_pass() -> Result<(), String> {
    let examples: [RefusalCase; 5] = [
        (
            &[0, 1, 1],
            &[None, Some(1.), Some(1.)],
            &[(1, Some(1.))],
            Rejection::NonconsecutivePicture,
        ),
        (
            &[0, 2, 3],
            &[None, Some(1.), Some(1.)],
            &[(2, Some(1.)), (3, Some(1.))],
            Rejection::NonconsecutivePicture,
        ),
        (
            &[0, 1, 2],
            &[None, Some(1.), Some(1.)],
            &[(1, Some(1.))],
            Rejection::MissingRun,
        ),
        (
            &[0, 1, 2],
            &[None, None, Some(1.)],
            &[(1, Some(1.)), (2, Some(1.))],
            Rejection::MissingPresenter,
        ),
        (
            &[0, 1, 2],
            &[None, Some(1.), Some(1.)],
            &[(1, Some(1.)), (1, Some(1.)), (2, Some(1.))],
            Rejection::DuplicateRun,
        ),
    ];
    for (ticks, picture, runs, reason) in examples {
        let report = correlated_cpu_report(
            ticks,
            &[0., 0.001, 0.002],
            picture,
            runs,
            0,
            true,
            COMBINED_BUDGET_MS,
        )?;
        assert!(
            report.rejected.contains_key(&reason),
            "{reason:?} was not recorded: {:?}",
            report.rejected
        );
        assert!(!report.passed);
    }
    let report = correlated_cpu_report(
        &[0, 1],
        &[0., 0.001],
        &[None, Some(1.)],
        &[(1, Some(1.))],
        0,
        false,
        COMBINED_BUDGET_MS,
    )?;
    assert!(report.complete);
    assert!(!report.passed, "an uncalibrated clock cannot pass");
    Ok(())
}

#[test]
fn warmup_negative_nan_and_budget() -> Result<(), String> {
    let report = correlated_cpu_report(
        &[0, 1, 2],
        &[0., 0.001, 0.002],
        &[None, None, Some(1.)],
        &[(2, Some(1.))],
        1,
        true,
        COMBINED_BUDGET_MS,
    )?;
    assert_eq!((report.matched, report.expected), (1, 1));
    assert!(report.passed);
    for value in [Some(-1.), Some(f64::NAN), Some(f64::INFINITY), None] {
        let report = correlated_cpu_report(
            &[0, 1],
            &[0., 0.001],
            &[None, Some(1.)],
            &[(1, value)],
            0,
            true,
            COMBINED_BUDGET_MS,
        )?;
        assert!(!report.passed);
        assert!(report.rejected.contains_key(&Rejection::InvalidCpuSample));
    }
    let report = correlated_cpu_report(
        &[0, 1],
        &[0., 0.010],
        &[None, Some(1.)],
        &[(1, Some(1.))],
        0,
        true,
        COMBINED_BUDGET_MS,
    )?;
    assert_eq!(report.p95_ms, Some(12.));
    assert!(!report.passed, "12 ms exceeds the 8 ms combined budget");
    let empty = correlated_cpu_report(&[], &[], &[], &[], 0, true, COMBINED_BUDGET_MS)?;
    assert!(!empty.passed);
    assert!(correlated_cpu_report(&[0], &[], &[], &[], 0, true, COMBINED_BUDGET_MS).is_err());
    Ok(())
}

#[test]
fn tail_uses_joint_rows_and_preserves_partial_window_counts() -> Result<(), String> {
    let mut raw = rows(19);
    raw.push((121, 5., 3., 2., 10.));
    raw.push((122, 2., 8., 10., 20.));
    let report = CpuReport {
        rows: raw
            .iter()
            .map(|&(tick, run, picture, gui, total)| CpuRow {
                tick,
                run_ms: run,
                picture_ms: picture,
                gui_ms: gui,
                total_ms: total,
            })
            .collect(),
        ..Default::default()
    };
    let tail = cpu_tail_report(&report, 120)?;
    assert_eq!(tail.tail_count, 2);
    assert_eq!(tail.tail_mean_ms, Some([3.5, 5.5, 6., 15.]));
    let top = tail.windows.first().ok_or("one window")?;
    assert_eq!(
        (top.first_tick, top.last_tick, top.count, top.tail_count),
        (121, 122, 2, 2)
    );
    assert!((top.p95_ms - 19.5).abs() < 1e-9);
    assert!(
        cpu_tail_report(&CpuReport::default(), 120)?
            .windows
            .is_empty()
    );
    assert!(cpu_tail_report(&report, 0).is_err());
    Ok(())
}

#[test]
fn startup_is_complete_exclusive_and_first_advancing_picture() -> Result<(), String> {
    let mut trace = StartupTrace::new(10.0, false, "test");
    trace.stage("audio", 11.0)?;
    assert!(!trace.picture(0, true, 12.0), "tick 0 is not advancing");
    trace.stage("first_picture_work", 12.0)?;
    assert!(trace.picture(1, true, 13.0));
    assert!(!trace.picture(2, true, 20.0), "startup finishes once");
    let report = trace.report(20.0);
    assert!((report.seconds - 3.0).abs() < 1e-9);
    let total: f64 = report.stages.iter().map(|(_, value)| value).sum();
    assert!((total - 3.0).abs() < 1e-9, "stages are exclusive");
    assert!(report.passed);
    Ok(())
}

#[test]
fn overrun_repeat_cancellation_and_audio_off_never_fake_a_pass() {
    for (repeat, duration) in [(false, 5.001), (true, 2.001)] {
        let mut trace = StartupTrace::new(0.0, repeat, "test");
        trace.picture(1, true, duration);
        let report = trace.report(duration);
        assert!(report.over_budget);
        assert!(!report.passed);
    }
    let mut trace = StartupTrace::new(0.0, false, "test");
    trace.picture(1, false, 1.0);
    assert!(!trace.report(1.0).passed, "silent startup cannot pass");
    let mut trace = StartupTrace::new(0.0, false, "test");
    trace.cancel(0.5);
    assert!(!trace.picture(1, true, 1.0));
    assert!(!trace.report(1.0).passed);
}

#[test]
fn a_backwards_startup_clock_is_refused() {
    let mut trace = StartupTrace::new(10.0, false, "test");
    assert!(trace.stage("audio", 9.0).is_err());
}

#[test]
fn stage_budgets_are_the_plan_table() {
    assert_eq!(Stage::ScriptWorld.budget_ms(), 2.0);
    assert_eq!(Stage::AnimationDynamics.budget_ms(), 2.0);
    assert_eq!(Stage::Publication.budget_ms(), 0.5);
    assert_eq!(Stage::PicturePreparation.budget_ms(), 1.5);
    assert_eq!(Stage::UploadSubmit.budget_ms(), 2.0);
    let mut timings = StageTimings::default();
    assert_eq!(timings.within_budget(Stage::Publication), None);
    timings.record(Stage::Publication, 0.4);
    assert_eq!(timings.within_budget(Stage::Publication), Some(true));
    timings.record(Stage::Publication, 9.0);
    assert_eq!(timings.within_budget(Stage::Publication), Some(false));
}

fn stage_rows(count: usize) -> Vec<RunStageRow> {
    (1..=count as i64)
        .map(|tick| RunStageRow {
            tick,
            script_world_ms: 0.10,
            animation_dynamics_ms: 0.20,
            publication_ms: 0.05,
            epilogue_ms: 0.01,
            total_ms: 0.36,
        })
        .collect()
}

fn calibrated() -> SimulationCalibration {
    SimulationCalibration {
        runs_measured: 100,
        interrupted_runs: 0,
        seeks: 0,
        silent_replays: 0,
    }
}

#[test]
fn a_stage_row_states_whether_its_parts_still_sum_to_its_whole() {
    let mut row = RunStageRow {
        tick: 1,
        script_world_ms: 1.0,
        animation_dynamics_ms: 2.0,
        publication_ms: 0.25,
        epilogue_ms: 0.05,
        total_ms: 3.30,
    };
    assert!(row.accounts_for_total());
    row.total_ms = 9.0;
    assert!(!row.accounts_for_total());
}

#[test]
fn calibration_needs_a_measurement_no_interruption_and_no_seek() {
    assert!(calibrated().calibrated());
    assert!(!SimulationCalibration::default().calibrated());
    let interrupted = SimulationCalibration {
        interrupted_runs: 1,
        ..calibrated()
    };
    assert!(!interrupted.calibrated());
    assert!(interrupted.statement().contains("NOT calibrated"));
    let seeked = SimulationCalibration {
        seeks: 1,
        ..calibrated()
    };
    assert!(!seeked.calibrated());
    assert!(calibrated().statement().starts_with("calibrated:"));
}

#[test]
fn a_window_selects_its_own_runs_and_an_empty_one_is_not_a_report_of_zeros() -> Result<(), String> {
    let rows = stage_rows(100);
    let full = run_stage_report(&rows, None, calibrated()).ok_or("100 rows is not empty")?;
    assert_eq!((full.first_tick, full.last_tick, full.runs), (1, 100, 100));
    let window =
        run_stage_report(&rows, Some((40, 60)), calibrated()).ok_or("ticks 40..60 are present")?;
    assert_eq!(
        (window.first_tick, window.last_tick, window.runs),
        (40, 60, 21)
    );
    assert_eq!(window.window, Some((40, 60)));
    assert!(run_stage_report(&rows, Some((500, 600)), calibrated()).is_none());
    assert!(run_stage_report(&[], None, calibrated()).is_none());
    Ok(())
}

#[test]
fn per_stage_percentiles_use_the_same_definition_as_the_ported_report() -> Result<(), String> {
    // Two samples, so the linear interpolation is visible: p95 of [10, 20]
    // is 19.5, exactly what `percentile_matches_numpy_linear_interpolation`
    // pins for the combined lane.
    let rows = vec![
        RunStageRow {
            tick: 1,
            script_world_ms: 10.0,
            animation_dynamics_ms: 0.0,
            publication_ms: 0.0,
            epilogue_ms: 0.0,
            total_ms: 10.0,
        },
        RunStageRow {
            tick: 2,
            script_world_ms: 20.0,
            animation_dynamics_ms: 0.0,
            publication_ms: 0.0,
            epilogue_ms: 0.0,
            total_ms: 20.0,
        },
    ];
    let report = run_stage_report(&rows, None, calibrated()).ok_or("two rows is not empty")?;
    assert_eq!(report.script_world.p95_ms, Some(19.5));
    assert_eq!(report.script_world.mean_ms, Some(15.0));
    assert_eq!(report.script_world.max_ms, Some(20.0));
    assert_eq!(report.script_world.within_budget, Some(false));
    // The update half is the two per-Run stages summed per Run *before*
    // the percentile, not two percentiles added.
    assert_eq!(report.update_half.p95_ms, Some(19.5));
    Ok(())
}

#[test]
fn an_unmeasured_stage_row_is_never_within_budget() -> Result<(), String> {
    let statistics = StageStatistics::of(&[], 2.0);
    assert_eq!(statistics.within_budget, None);
    assert_eq!(statistics.count, 0);
    assert_eq!(statistics.max_ms, None);
    let report =
        run_stage_report(&stage_rows(4), None, calibrated()).ok_or("four rows is not empty")?;
    assert_eq!(report.within_run_budgets(), Some(true));
    assert_eq!(report.inconsistent_rows, 0);
    assert_eq!(report.cpu_proxy, CPU_PROXY);
    assert!(report.calibrated);
    Ok(())
}

#[test]
fn inconsistent_rows_are_counted_rather_than_rounded_away() -> Result<(), String> {
    let mut rows = stage_rows(4);
    if let Some(row) = rows.get_mut(2) {
        row.total_ms = 99.0;
    }
    let report = run_stage_report(&rows, None, calibrated()).ok_or("four rows is not empty")?;
    assert_eq!(report.inconsistent_rows, 1);
    Ok(())
}

#[test]
fn upload_cost_cannot_disappear_from_the_combined_gate() -> Result<(), String> {
    let samples =
        picture_work_cpu_samples(&[None, Some(1.0), Some(5.0)], &[None, Some(7.0), Some(3.0)])?;
    let report = combined_run_picture_report(
        &[0, 1, 2],
        &samples,
        &[(1, Some(1.0)), (2, Some(1.0))],
        0,
        true,
        COMBINED_BUDGET_MS,
    )?;
    assert!(report.complete);
    assert_eq!(report.p95_ms, Some(9.0));
    assert!(!report.passed);
    let missing = picture_work_cpu_samples(&[None, Some(1.0)], &[None, None])?;
    let refused = combined_run_picture_report(
        &[0, 1],
        &missing,
        &[(1, Some(1.0))],
        0,
        true,
        COMBINED_BUDGET_MS,
    )?;
    assert!(!refused.complete);
    assert_eq!(refused.rejected.get(&Rejection::MissingPresenter), Some(&1));
    assert!(picture_work_cpu_samples(&[], &[None]).is_err());
    let invalid = picture_work_cpu_samples(&[Some(-1.0)], &[Some(2.0)])?;
    assert!(invalid.first().copied().flatten().is_some_and(f64::is_nan));
    Ok(())
}

#[test]
fn the_run_and_picture_gate_keeps_every_ported_refusal_rule() -> Result<(), String> {
    // Three tags, two joined intervals, one Run and one picture each: the
    // same join `correlated_cpu_report` performs, with no GUI lane.
    let report = combined_run_picture_report(
        &[0, 1, 2],
        &[None, Some(1.0), Some(4.0)],
        &[(1, Some(4.0)), (2, Some(1.0))],
        0,
        true,
        COMBINED_BUDGET_MS,
    )?;
    assert_eq!(report.matched, 2);
    assert!(report.complete);
    // Joined before the percentile: both totals are 5, so p95 is 5.
    assert_eq!(report.p95_ms, Some(5.0));
    assert!(report.passed);
    // An uncalibrated window cannot pass however good the numbers are.
    let uncalibrated = combined_run_picture_report(
        &[0, 1, 2],
        &[None, Some(1.0), Some(4.0)],
        &[(1, Some(4.0)), (2, Some(1.0))],
        0,
        false,
        COMBINED_BUDGET_MS,
    )?;
    assert!(!uncalibrated.passed);
    // A skipped tick is a refusal, not a reduced denominator.
    let skipped = combined_run_picture_report(
        &[0, 2],
        &[None, Some(1.0)],
        &[(2, Some(1.0))],
        0,
        true,
        COMBINED_BUDGET_MS,
    )?;
    assert!(!skipped.complete);
    assert_eq!(
        skipped.rejected.get(&Rejection::NonconsecutivePicture),
        Some(&1)
    );
    Ok(())
}

#[test]
fn bounded_samples_keep_exact_counts_and_maxima() {
    let mut samples = StageSamples::new(4);
    for value in [1.0, 2.0, 3.0, 4.0, 50.0, 6.0] {
        samples.record(value);
    }
    assert_eq!(
        (samples.count(), samples.dropped(), samples.retained()),
        (6, 2, 4)
    );
    assert_eq!(samples.max_ms(), 50.0);
    assert!(
        samples
            .mean_ms()
            .is_some_and(|mean| (mean - 11.0).abs() < 1e-9)
    );
}

#[test]
fn picture_phase_does_not_mistake_simulation_lead_for_display_error() {
    use crate::audio_lane::PictureAudioSample;
    let mut status = audio_status();
    status.picture_samples = vec![
        PictureAudioSample {
            picture_tick: 6,
            phase_ticks: -0.5,
            uncertainty_ticks: 1.6,
        },
        PictureAudioSample {
            picture_tick: 16,
            phase_ticks: 0.25,
            uncertainty_ticks: 1.6,
        },
    ];
    let json = audio_report_json(&status);
    assert_eq!(
        json["picture_audio_phase"]["estimate_within_one_tick"],
        true
    );
    assert_eq!(json["picture_audio_phase"]["first_picture_tick"], 6);
    assert_eq!(json["picture_audio_phase"]["uncertainty_p95_ticks"], 1.6);
    assert!(
        json["clock_drift_ticks"]["p50"]
            .as_f64()
            .is_some_and(|value| value < -4.0)
    );
    status.picture_samples.clear();
    assert!(
        audio_report_json(&status)["picture_audio_phase"]["estimate_within_one_tick"].is_null()
    );
}

fn audio_status() -> crate::audio_lane::AudioLaneStatus {
    use crate::audio_lane::{AssetFacts, AudioSample, ProbeOutcome, VoiceComparison};
    use lycoris_audio::playback_service::{PublicationStats, ServiceDiagnostics, SinkTotals};
    crate::audio_lane::AudioLaneStatus {
        attached: true,
        master: true,
        device: "test endpoint at 48000 Hz stereo".to_owned(),
        device_rate: 48_000,
        state: "stopped".to_owned(),
        muted: true,
        diagnostics: ServiceDiagnostics {
            late_se: 1,
            starvation_frames_bgm: 800,
            producer_stalls: 2,
            device_underrun_frames: 96,
            device_underrun_chunks: 1,
            seeks: 1,
            seek_gap_frames: 160_000,
            blocks_rendered: 600,
            blocks_submitted: 600,
            timeline_frames_submitted: 480_000,
            ..ServiceDiagnostics::default()
        },
        totals: SinkTotals {
            callbacks: 1_003,
            output_frames: 480_000,
            rendered_frames: 477_696,
            ..SinkTotals::default()
        },
        publication: PublicationStats {
            published: 600,
            consumed: 600,
            requests_consumed: 70,
            flushed_on_seek: 3,
            out_of_order: 0,
            generation: 2,
            ..PublicationStats::default()
        },
        samples: vec![
            AudioSample {
                simulation_tick: 10,
                audio_tick: 6,
                drift_ticks: -4.0,
                lead_frames: 3_200,
                uncertainty_frames: 1_280,
                playing: true,
            },
            AudioSample {
                simulation_tick: 20,
                audio_tick: 16,
                drift_ticks: -4.5,
                lead_frames: 3_200,
                uncertainty_frames: 1_280,
                playing: true,
            },
            // Taken before the device started: not a drift measurement.
            AudioSample {
                simulation_tick: 1,
                audio_tick: 0,
                drift_ticks: -1.0,
                lead_frames: 0,
                uncertainty_frames: 0,
                playing: false,
            },
        ],
        picture_samples: Vec::new(),
        probe: ProbeOutcome {
            ticks: 600,
            seconds: 0.42,
            publications: 600,
            requests: 70,
            bank_aliases: vec![7_570],
            voice_aliases: vec![340_201_001],
            music: vec![25],
            ..ProbeOutcome::default()
        },
        assets: AssetFacts {
            banks_loaded: 1,
            voices_loaded: 1,
            voice_bytes: 4_096,
            music_prepared: 1,
            ..AssetFacts::default()
        },
        voices: vec![VoiceComparison {
            tick: 40,
            alias: 340_201_001,
            session_hold_ticks: 21,
            service_first_tick: 40,
            service_last_tick: 59,
            service_span_ticks: 20,
            service_voiced_ticks: 20,
            silent: false,
        }],
        notes: vec!["a stated policy".to_owned()],
    }
}

#[test]
fn the_drift_distribution_ignores_readings_taken_while_nothing_played() {
    let status = audio_status();
    let drift = DriftStatistics::of(&status.samples);
    assert_eq!((drift.samples, drift.playing_samples), (3, 2));
    assert!(
        drift
            .mean_ticks
            .is_some_and(|mean| (mean + 4.25).abs() < 1e-9)
    );
    assert_eq!(drift.min_ticks, Some(-4.5));
    assert_eq!(drift.max_ticks, Some(-4.0));
    assert_eq!(drift.spread_ticks, Some(0.5));
}
