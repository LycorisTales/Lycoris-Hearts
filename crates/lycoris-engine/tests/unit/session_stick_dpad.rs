//! Radi+0x580, the byte that lets CRadiPad::ReadPad (USA2BDE20) OR the left
//! stick's directions into the held word (2BE0F8..2BE188), through real pad
//! samples and the windows that save, set and restore it.
use super::*;
use crate::{
    message::{
        mission_window::MissionRow,
        window::{Overlay, WindowProcessState, message},
    },
    pad::{DOWN, LEFT, Ps2PadState, RIGHT, UP},
    world::background_global::EmptyMapFixtureAssets,
};

const DIRECTIONS: u16 = UP | RIGHT | DOWN | LEFT;
const MISSION: u32 = 1;
const TRAINING: u32 = 17;

fn with_stick_stack(work: impl FnOnce() -> io::Result<()> + Send + 'static) -> io::Result<()> {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(work)?
        .join()
        .map_err(|_| io::Error::other("stick-as-D-pad test panicked"))?
}

fn stick_session() -> io::Result<PlaybackSession> {
    let words = [0x0144_5645, 0, 0]
        .into_iter()
        .chain(std::iter::repeat_n(0x0f, 256))
        .chain([0]);
    let prepared = PreparedEvent {
        identity: PreparedIdentity {
            source_revision: "stick-dpad-fixture".into(),
            build: GameBuild::Usa,
            semantic_version: "test",
            layout_version: LAYOUT_VERSION,
        },
        entry: EventEntry {
            file: 0,
            script: 1,
            mode: 1,
            schedule_percent: 0.0,
        },
        payload: words.flat_map(u32::to_le_bytes).collect::<Vec<_>>().into(),
        dependencies: Default::default(),
        discovery: Default::default(),
        diagnostics: vec![],
    };
    let mut options =
        SessionOptions::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(7));
    options.policy.accuracy = crate::accuracy::AccuracyPolicy::Preview;
    let mut session = PlaybackSession::start(prepared, Box::new(EmptyMapFixtureAssets), options)?;
    session.world.application.installed = true;
    session.world.application.flags_176 = 0x30;
    session.world.map.displayed = Some(754);
    session.set_initial_playtime(123)?;
    session
        .world
        .messages
        .windows
        .set_overlay_running(Overlay::Field, true);
    session.record_inputs(true);
    Ok(session)
}

/// A connected pad with no button down and the left stick's Y axis at `y`
/// (128 is centre, 255 full down, 0 full up).
fn stick(y: u8) -> Ps2PadState {
    Ps2PadState {
        connected: true,
        sticks: [128, y, 128, 128],
        ..Default::default()
    }
}

/// Start the mission list (CMissionManager) with three rows and frame it in.
fn open_mission(session: &mut PlaybackSession) {
    let tick = session.world.tick();
    let windows = &mut session.world.messages.windows;
    assert!(windows.send(tick, MISSION, message::START, None));
    let rows: Vec<MissionRow> = (1..=3)
        .map(|mission| MissionRow { mission, status: 1 })
        .collect();
    windows.set_mission_session(&rows, 0);
    assert!(windows.send(tick, MISSION, message::OPEN, None));
}

fn mission_cursor(session: &PlaybackSession) -> usize {
    match &session
        .world
        .messages
        .windows
        .get(MISSION)
        .expect("the mission window")
        .state
    {
        WindowProcessState::Mission(window) => window.cursor,
        _ => panic!("window 1 is the mission window"),
    }
}

/// CRadiScript::CheckCondition_03 (USA2C9DD0) asked for D-pad Down, on the
/// held word and then on the new-press word (byte 2 bit 1).
fn script_sees_down(session: &PlaybackSession) -> [bool; 2] {
    [u32::from(DOWN), u32::from(DOWN) | 0x0002_0000].map(|word0| {
        crate::world::pad::evaluate(
            word0,
            0,
            session.world.pad.held,
            session.world.pad.edge,
            false,
            false,
            false,
        )
        .result
    })
}

#[test]
fn field_stick_sets_no_direction_bit_while_radi_580_is_clear() -> io::Result<()> {
    with_stick_stack(|| {
        let mut session = stick_session()?;
        assert_eq!(*session.world.stick_as_dpad_mut(), 0);
        session.set_pad_state(stick(255));
        session.run()?;
        assert_eq!(
            session.world.pad.held & DIRECTIONS,
            0,
            "ReadPad USA2BE0FC skips the fold while pad+0x58 is zero"
        );
        assert_eq!(session.world.pad.edge & DIRECTIONS, 0);
        assert_eq!(session.world.pad.stick_directions, 0);
        assert_eq!(
            script_sees_down(&session),
            [false; 2],
            "a script pad test on a D-pad bit does not pass on the stick"
        );

        // The same held sample folds once the byte is set, and the first
        // folded Run is a new press (2BE244..2BE260).
        *session.world.stick_as_dpad_mut() = 1;
        session.run()?;
        assert_eq!(session.world.pad.held & DIRECTIONS, DOWN);
        assert_eq!(session.world.pad.edge & DIRECTIONS, DOWN);
        assert_eq!(session.world.pad.stick_directions, DOWN);
        assert_eq!(script_sees_down(&session), [true; 2]);
        session.run()?;
        assert_eq!(session.world.pad.held & DIRECTIONS, DOWN);
        assert_eq!(
            session.world.pad.edge & DIRECTIONS,
            0,
            "a held stick is not a new press on the next Run"
        );
        Ok(())
    })
}

#[test]
fn stick_moves_a_window_cursor_and_frame_out_restores_radi_580() -> io::Result<()> {
    with_stick_stack(|| {
        let mut session = stick_session()?;
        open_mission(&mut session);
        session.set_pad_state(stick(128));
        for _ in 0..20 {
            session.run()?;
        }
        assert_eq!(
            *session.world.stick_as_dpad_mut(),
            1,
            "CMissionManager::winFrameIn USA38F438..38F44C saved 0 and wrote 1"
        );
        assert_eq!(mission_cursor(&session), 0);

        session.set_pad_state(stick(255));
        session.run()?;
        assert_eq!(session.world.pad.held & DIRECTIONS, DOWN);
        assert_eq!(session.world.pad.edge & DIRECTIONS, DOWN);
        assert_eq!(
            mission_cursor(&session),
            1,
            "the stick's folded Down edge moved the list cursor"
        );

        // winFrameOut USA38F380..38F388 writes the saved byte back; from the
        // next ReadPad the stick is no direction again.
        session.set_pad_state(stick(128));
        session.run()?;
        let tick = session.world.tick();
        assert!(
            session
                .world
                .messages
                .windows
                .send(tick, MISSION, message::CLOSE, None)
        );
        assert_eq!(*session.world.stick_as_dpad_mut(), 0);
        session.set_pad_state(stick(255));
        session.run()?;
        assert_eq!(session.world.pad.held & DIRECTIONS, 0);
        assert_eq!(session.world.pad.edge & DIRECTIONS, 0);
        assert_eq!(script_sees_down(&session), [false; 2]);
        Ok(())
    })
}

#[test]
fn saved_state_round_trip_keeps_radi_580_and_its_window_copies() -> io::Result<()> {
    with_stick_stack(|| {
        let mut session = stick_session()?;
        open_mission(&mut session);
        assert_eq!(*session.world.stick_as_dpad_mut(), 1);
        // A second manager frames in after the byte was last read: its store
        // is still waiting in the window runtime when the state is saved.
        let tick = session.world.tick();
        let windows = &mut session.world.messages.windows;
        assert!(windows.send(tick, TRAINING, message::START, None));
        assert!(windows.send(tick, TRAINING, message::OPEN, None));
        assert!(windows.stick_dpad_pending());

        let application = crate::snapshot::encode(&session.world.application)?;
        let windows = crate::snapshot::encode(&session.world.messages.windows)?;
        let pad = crate::snapshot::encode(&session.world.pad)?;
        let mut restored = stick_session()?;
        restored.world.application = crate::snapshot::decode(&application, None)?;
        restored.world.messages.windows = crate::snapshot::decode(&windows, None)?;
        restored.world.pad = crate::snapshot::decode(&pad, None)?;
        assert_eq!(restored.world.application, session.world.application);
        assert_eq!(restored.world.application.stick_as_dpad, 1);
        assert!(restored.world.messages.windows.stick_dpad_pending());

        // Training saved 1 (the mission list held the byte) and writes it
        // back; the mission list then writes back the 0 it saved before the
        // round trip.
        assert_eq!(*restored.world.stick_as_dpad_mut(), 1);
        let tick = restored.world.tick();
        assert!(
            restored
                .world
                .messages
                .windows
                .send(tick, TRAINING, message::CLOSE, None)
        );
        assert_eq!(*restored.world.stick_as_dpad_mut(), 1);
        assert!(
            restored
                .world
                .messages
                .windows
                .send(tick, MISSION, message::CLOSE, None)
        );
        assert_eq!(*restored.world.stick_as_dpad_mut(), 0);
        Ok(())
    })
}
