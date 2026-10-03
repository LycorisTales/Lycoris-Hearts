//! Cold replay must preserve sparse analog input, including unchanged spans.
use super::*;
use crate::lycostate::LycoState;
use lycoris_engine::{game_state::SeedSource, pad::Ps2PadState};

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source"]
fn playtest_sparse_analog_input_cold_state_matches_every_run() -> io::Result<()> {
    let mut request = real_native_title_request()?;
    request.field_entry = Some(SeedSource::FreshR1);
    request.accuracy_preview = true;
    request.seed = 806_700;
    request.fast_seed = None;
    let (mut live, _) = start_session(&request, || false)?;
    let mut previous = None;
    let mut pad = Ps2PadState::default();
    let mut digests = Vec::new();
    for tick in 1..=360 {
        let sticks = match tick {
            80..=139 => [128 + ((tick - 80) % 32) as u8, 0, 128, 128],
            140..=179 => [255, 128, 128, 128],
            180..=219 => [0, 184, 128, 128],
            250..=279 => [147, 55, 128, 128],
            _ => [128; 4],
        };
        if previous != Some(sticks) {
            pad.sample(true, 0, sticks, [0; 12]);
            live.set_pad_state(pad);
            previous = Some(sticks);
        }
        let outcome = live.run()?;
        assert_eq!(outcome.tick.0, tick);
        digests.push(outcome.digest);
        if let Some(frame) = live
            .world()
            .dissolve_frame
            .filter(|frame| frame.capture_pending)
        {
            live.set_dissolve_capture_ready(frame.id);
        }
    }
    let transcript = live.export_replay_transcript();
    assert!(
        transcript.boundaries.len() < 100,
        "unchanged controller samples stay sparse"
    );
    assert_eq!(live.world().map.displayed, Some(754));
    let state = LycoState::capture(&request, transcript, serde_json::json!({}))?;
    let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/playtest-replay-tests")
        .join(format!("sparse-analog-{}", std::process::id()));
    std::fs::create_dir_all(&directory)?;
    let path = directory.join("captured.lycostate");
    LycoState::write(&path, &state)?;
    let state = LycoState::read(&path)?;
    let (restored_request, _) = state.restore_request(Some(&request.game_path))?;
    drop(live);
    let (mut restored, _) = start_session(&restored_request, || false)?;
    restored.install_replay_transcript(state.transcript()?)?;
    for (index, expected) in digests.iter().enumerate() {
        let outcome = restored.replay_transcript_step()?;
        assert_eq!(
            &outcome.digest,
            expected,
            "cold replay diverged at tick {}",
            index + 1
        );
    }
    assert_eq!(restored.last_digest(), state.saved_digest());
    assert!(restored.replay_transcript_target().is_none());
    std::fs::remove_file(path)?;
    std::fs::remove_dir(directory)?;
    Ok(())
}
