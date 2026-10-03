//! Source field regressions from Playtest3. Historical envelopes are adapted
//! only in memory by the research reader; original capture files are unchanged.
use super::research_state::{open_source_state, replay_source_step};
use std::{io, path::PathBuf};

fn required_path(name: &str) -> io::Result<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other(format!("{name} required")))
}

#[test]
#[ignore = "requires source data and Playtest3 Session1 capture0006"]
fn real_source_playtest3_sand_camera_follows_script_default_capture() -> io::Result<()> {
    use lycoris_engine::{movement::move_state, pad::Ps2PadState};
    let (mut session, _, target) = open_source_state(
        &required_path("LYCORIS_RESEARCH_STATE")?,
        &required_path("LYCORIS_GAME_PATH")?,
    )?;
    assert_eq!(target, 4024, "use the original sand camera mark capture");
    let mut first_y = None;
    let mut last_y = None;
    let mut first_eye = None;
    let mut last_eye = None;
    let mut throws = 0;
    let mut cleared = false;
    for _ in 0..target + 400 {
        if session.tick().0 < target {
            replay_source_step(&mut session, target)?;
        } else {
            let mut pad = Ps2PadState::default();
            pad.sample(true, 0, [128; 4], [0; 12]);
            session.set_pad_state(pad);
            session.run()?;
        }
        let world = session.world();
        if world.map.displayed != Some(394) {
            continue;
        }
        let hero = world
            .actors
            .find(1, 0)
            .and_then(|id| world.actors.get(id))
            .ok_or_else(|| io::Error::other("source field hero missing"))?;
        let sand = session
            .interpreter()
            .slots()
            .iter()
            .any(|slot| slot.live() && slot.mode() == 3 && slot.script_number == 197);
        if sand && hero.movement.state() == move_state::THROW_TO_POINT {
            assert_eq!(
                world.camera_system.capture_character,
                Some((1, 0)),
                "Command55 must resolve SCR_DATA's common character before capture"
            );
            assert!(world.camera_system.wants_capture_source());
            let camera = world
                .camera_system
                .frame
                .ok_or_else(|| io::Error::other("source sand camera frame missing"))?;
            first_y.get_or_insert(camera.target[1]);
            first_eye.get_or_insert(camera.eye[1]);
            last_y = Some(camera.target[1]);
            last_eye = Some(camera.eye[1]);
            throws += 1;
        }
        // Offset832 arms a finite60-frame capture, then offset844 waits for
        // the camera transition. The source may retain the character key after
        // that lifetime expires; capture ownership is wants_capture_source().
        if !sand
            && throws > 0
            && hero.floor.landscape_follow
            && !world.camera_system.wants_capture_source()
        {
            assert!(world.camera_system.system.capture().life_0c <= 0.0);
            assert!(!session.interpreter().flags.get(0));
            cleared = true;
            break;
        }
    }
    let target_delta = last_y
        .zip(first_y)
        .map_or(0.0, |(last, first)| last - first);
    let eye_delta = last_eye
        .zip(first_eye)
        .map_or(0.0, |(last, first)| last - first);
    eprintln!(
        "PLAYTEST3_SAND_CAMERA throws={throws} target_dy={target_delta} eye_dy={eye_delta} cleared={cleared}"
    );
    assert!(
        throws > 200 && target_delta > 2500.0 && eye_delta > 2500.0 && cleared,
        "camera must descend with Jack through the authored four throws and settle"
    );
    Ok(())
}

#[test]
#[ignore = "requires source data and Playtest3 Session2 capture0024"]
fn real_source_playtest3_counter_admits_friends_before_nearby_reactions() -> io::Result<()> {
    use lycoris_engine::{
        message::camp_windows::PartyPanel,
        pad::{CROSS, Ps2PadState},
    };
    let (mut session, _, target) = open_source_state(
        &required_path("LYCORIS_RESEARCH_STATE")?,
        &required_path("LYCORIS_GAME_PATH")?,
    )?;
    assert_eq!(
        target, 1788,
        "use the original Friends counter mark capture"
    );
    let mut admitted_at = None;
    // Preserve the actual approach and Circle edges up to the first admitted
    // counter script. The historical capture was made after that failed input.
    for _ in 0..1200 {
        replay_source_step(&mut session, target)?;
        let book = session.interpreter().slots().iter().any(|slot| {
            slot.live()
                && slot.mode() == 3
                && slot.script_number == 100
                && slot.defaults.character == 1
        });
        if !book {
            continue;
        }
        assert_eq!(session.world().map.displayed, Some(504));
        assert!(
            !session
                .interpreter()
                .slots()
                .iter()
                .any(|slot| slot.live() && matches!(slot.mode(), 0x0c | 0x0d)),
            "Collision's source map100 prologue must precede CheckAround reaction admission"
        );
        let hero = session
            .world()
            .actors
            .find(1, 0)
            .and_then(|id| session.world().actors.get(id))
            .ok_or_else(|| io::Error::other("source counter hero missing"))?;
        assert_eq!((hero.floor.land_event >> 16) & 255, 100);
        admitted_at = Some(session.tick().0);
        eprintln!(
            "PLAYTEST3_FRIENDS admitted_at={} hero={:?} yaw={}",
            session.tick().0,
            hero.placement.position,
            hero.placement.posture.yaw
        );
        break;
    }
    assert!(
        admitted_at.is_some(),
        "the recorded approach and Circle must admit the source map504 book script"
    );
    // Advance the source prompt with ordinary player confirmation, then verify
    // the real window13 controller publishes both party and Friends panels.
    for run in 0..300 {
        let buttons = if run % 24 == 12 { CROSS } else { 0 };
        let mut pad = Ps2PadState::default();
        pad.sample(true, buttons, [128; 4], [0; 12]);
        session.set_pad_state(pad);
        session.run()?;
        if !session
            .world()
            .messages
            .windows
            .get(13)
            .is_some_and(|window| window.accepting_input())
        {
            continue;
        }
        let cards = session.world().messages.windows.publish().camp_cards;
        assert!(cards.iter().any(|card| card.window == 13
            && card.party_panel == Some(PartyPanel::CurrentParty)));
        assert!(
            cards
                .iter()
                .any(|card| card.window == 13 && card.party_panel == Some(PartyPanel::Friends))
        );
        eprintln!(
            "PLAYTEST3_FRIENDS ready_at={} panels=current-party,friends",
            session.tick().0
        );
        return Ok(());
    }
    Err(io::Error::other(
        "source counter failed to reach the live Friends chooser",
    ))
}
