use super::{
    audio_lane::{AudioLane, AudioOptions},
    media_output::MediaOutputClient,
    playback::{PlayRequest, start_session},
};
use lycoris_engine::{pad::Ps2PadState, world::AudioRequestKind};
use std::{
    io,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

fn request() -> io::Result<PlayRequest> {
    let game_path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH USA source is required"))?;
    Ok(PlayRequest {
        dialogue_mode: Default::default(),
        sound_output: 0,
        accuracy_preview: false,
        game_path,
        file: 990,
        script: 256,
        mode: 3,
        seed: 0,
        fast_seed: Some(0),
        current_character: 1,
        widescreen: false,
        world_clock_start_ticks: super::playback::DEFAULT_WORLD_CLOCK_TICKS,
        ticks: None,
        witness: None,
        fast_forward: None,
        capture_hold: None,
        window_capture_holds: Vec::new(),
        window_capture_fast_forward_lead: None,
        preload_trigger_map: false,
        starting_map: Some(990),
        session_seed: None,
        field_entry: Some(lycoris_engine::game_state::SeedSource::DebugR2),
        normal_playtime: None,
        title_save_available: None,
        title_resume_flags: None,
        debug_block: false,
        player_attached: true,
        window_auto_confirm: None,
        message_auto_advance: false,
        voice_source_2: None,
        primary_voice_source: None,
        dual_voice_wait: false,
    })
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn jack_walking_real_source_publishes_map_bank_footsteps() -> io::Result<()> {
    let request = request()?;
    let (mut session, _) = start_session(&request, || false)?;
    let mut audio = AudioLane::attach_to_output(
        &request,
        &AudioOptions {
            enabled: true,
            ..AudioOptions::default()
        },
        session.generation().0,
        MediaOutputClient::detached(),
    );
    let sender = audio
        .sender()
        .ok_or_else(|| io::Error::other("audio lane did not attach"))?;
    let mut start = None;
    let mut pad = Ps2PadState::default();
    let mut footsteps = Vec::new();
    for tick in 0..360 {
        if tick == 90 {
            start = session
                .world()
                .actors
                .find_any_variant(1)
                .and_then(|id| session.world().actors.get(id))
                .map(|actor| actor.placement.position);
        }
        let sticks = if (90..300).contains(&tick) {
            [128, 32, 128, 128]
        } else {
            [128; 4]
        };
        pad.sample(true, 0, sticks, [0; 12]);
        session.set_pad_state(pad);
        let mut outcome = session.run()?;
        let mut ids = Vec::new();
        let walking = (90..300).contains(&tick);
        outcome.audio.requests.retain(|request| match request.kind {
            // Surface 1..15, gait 0..7 and the run offset 6 bound native
            // footstep ids to 0..179. Filtering to the real input window also
            // excludes startup/map-script SE such as the observed id 227.
            AudioRequestKind::SePlay { bank: 8, id, .. } if walking && id < 180 => {
                ids.push(id);
                true
            }
            _ => false,
        });
        footsteps.extend(ids.into_iter().map(|id| (tick, id)));
        sender.publish_with_map(&outcome.audio, session.world().map.displayed)?;
    }
    let end = session
        .world()
        .actors
        .find_any_variant(1)
        .and_then(|id| session.world().actors.get(id))
        .map(|actor| actor.placement.position)
        .ok_or_else(|| io::Error::other("walking probe lost Jack"))?;
    let start = start.ok_or_else(|| io::Error::other("startup did not create Jack"))?;
    eprintln!("MOVEMENT_AUDIO start={start:?} end={end:?} footsteps={footsteps:?}");
    assert!(
        (end.x - start.x).abs() + (end.z - start.z).abs() > 10.0,
        "probe input did not move Jack"
    );
    assert!(
        !footsteps.is_empty(),
        "real Jack movement produced no bank-8 footstep requests"
    );
    sender.close();
    audio.complete();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !audio.is_drained() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(2));
    }
    assert!(audio.is_drained(), "isolated footstep audio did not drain");
    audio.finish();
    let mix_peak = audio.rendered_mix_peak();
    eprintln!("MOVEMENT_AUDIO_PCM peak={mix_peak} footsteps={footsteps:?}");
    assert!(
        mix_peak > 0,
        "isolated real-source footsteps rendered silent PCM"
    );
    Ok(())
}
