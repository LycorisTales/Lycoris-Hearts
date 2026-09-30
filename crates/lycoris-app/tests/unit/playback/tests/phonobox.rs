//! Source-derived phonobox route; debug seed/contact are explicit fixture inputs.
use super::*;
use lycoris_engine::message::{
    WindowInput,
    item_select_window::{ItemSelectFocus, ItemSelectPhase},
};

#[test]
#[ignore = "requires LYCORIS_GAME_PATH source; Record Window console contact"]
fn real_phonobox_play_confirm_notes_and_exit() -> io::Result<()> {
    let mut request = real_native_title_request()?;
    request.accuracy_preview = true;
    request.field_entry = Some(lycoris_engine::game_state::SeedSource::DebugR2);
    let (bootstrap, _) = start_session(&request, || false)?;
    let mut seed = lycoris_engine::game_state::SessionSeed::Ready(Box::new(
        bootstrap.world().session_seed.clone().unwrap(),
    ));
    let ready = seed.ready_mut().unwrap();
    let location = lycoris_engine::game_state::ReturnLocation {
        map: 754,
        position: [36, 0, 426],
    };
    let position = [36.36338f32, 0.0000501, 425.7086, 1.0];
    let posture = [0.0, 4.341665f32.to_radians(), 0.0, 1.0];
    ready.entry.active_map = Some(754);
    ready.entry.return_location = Some(location);
    ready.entry.hero_position = position.map(f32::to_bits);
    ready.entry.hero_posture = posture.map(f32::to_bits);
    ready.state.config.set_return_location(location);
    ready.state.config.set_hero_position(position);
    ready.state.config.set_hero_posture(posture);
    ready.state.config.set_startup_script(0, 0);
    let bytes = ready.resources.item_parameters.clone();
    let table = lycoris_formats::item_parameters::ItemParameters::parse(&bytes, bytes.len() / 28)?;
    let record = (1..bytes.len() / 28)
        .find(|&i| {
            table
                .record(i as u32)
                .is_ok_and(|r| r.kind() == 5 && r.record_music() != 0)
        })
        .unwrap() as u32;
    ready
        .state
        .people
        .get_mut(260)
        .unwrap()
        .inventory
        .set_possession_item(&table, record, 1)?;
    request.session_seed = Some(seed);
    let (mut session, _) = start_session(&request, || false)?;
    let mut pad = lycoris_engine::pad::Ps2PadState::default();
    let mut stage = 0;
    let mut confirmed_at = None;
    let mut exit_at = None;
    let mut last = String::new();
    let mut first_portrait = None;
    let mut first_choices = None;
    for tick in 0..1800 {
        let world = session.world();
        let live = world.talk.snapshot.balloon.live.as_ref();
        let item = world.talk.snapshot.windows.item_select.as_ref();
        let slots: Vec<_> = session
            .interpreter()
            .slots()
            .iter()
            .filter(|s| s.live() && s.mode() == 3 && s.script_number == 103)
            .map(|s| s.cursor.0)
            .collect();
        let status = format!(
            "stage={stage} slots={slots:?} talk={} balloon={:?} item={:?} value26={} notes={:?} portraits={}",
            world.talk.snapshot.window_open(),
            live.map(|b| (b.cursor, b.accepting_input, b.count)),
            item.map(|w| (w.subtype, w.phase, w.focus, w.cursor)),
            session.interpreter().values.global[26],
            world.map.visibility.resolved(0, b"EVA_NOTE"),
            world.messages.bustup.live()
        );
        if status != last {
            eprintln!("PHONO tick={} {status}", session.tick().0);
            last = status;
        }
        if first_portrait.is_none() && world.messages.bustup.live() > 0 {
            first_portrait = Some(session.tick().0);
            assert!(world.talk.snapshot.window_open());
            assert!(
                world.talk.snapshot.obi.visible,
                "the first portrait and raised dialogue band must publish together"
            );
        }
        if first_choices.is_none() && live.is_some() {
            first_choices = Some(session.tick().0);
            assert!(
                first_portrait.is_some_and(|first| session.tick().0 - first <= 1),
                "the selection must publish by the Run after its portrait"
            );
        }
        let mut held = 0;
        let mut input = None;
        if tick % 8 == 0 {
            if let Some(item) = item.filter(|w| w.phase == ItemSelectPhase::Active) {
                assert_eq!(item.subtype, 6, "first phonobox choice is Play");
                match stage {
                    0 | 1 => {
                        if item.cursor == 0 {
                            input = Some(WindowInput::Down);
                        } else {
                            input = Some(WindowInput::Confirm);
                            stage = 2;
                        }
                    }
                    2 if item.focus == ItemSelectFocus::Confirm => {
                        assert_eq!(
                            session.interpreter().values.global[26],
                            0,
                            "selection must not play before Yes"
                        );
                        input = Some(WindowInput::Cancel);
                        stage = 3;
                    }
                    3 if item.focus == ItemSelectFocus::List => {
                        input = Some(WindowInput::Confirm);
                        stage = 4;
                    }
                    4 if item.focus == ItemSelectFocus::Confirm => {
                        input = Some(WindowInput::Confirm);
                        stage = 5;
                        confirmed_at = Some(tick);
                    }
                    5 if item.focus == ItemSelectFocus::List
                        && confirmed_at.is_some_and(|t| tick > t + 40) =>
                    {
                        assert_ne!(session.interpreter().values.global[26], 0);
                        assert_eq!(world.map.visibility.resolved(0, b"EVA_NOTE"), Some(1.0));
                        input = Some(WindowInput::Cancel);
                        stage = 6;
                    }
                    _ => {}
                }
            } else if let Some(balloon) = live.filter(|b| b.accepting_input) {
                let target = if stage >= 6 {
                    i32::from(balloon.count) - 1
                } else {
                    0
                };
                input = Some(if balloon.cursor < target {
                    WindowInput::Down
                } else {
                    WindowInput::Confirm
                });
                if stage >= 6 && balloon.cursor == target {
                    stage = 7;
                    exit_at = Some(tick);
                }
            } else if world.talk.snapshot.window_open() {
                held = lycoris_engine::pad::CROSS;
            } else if stage == 0 {
                held = lycoris_engine::pad::CIRCLE;
            }
        }
        if stage == 7 && exit_at.is_some_and(|t| tick > t + 60) {
            assert!(!world.talk.snapshot.window_open());
            assert!(item.is_none());
            assert!(!session.interpreter().flags.get(0));
            assert_eq!(
                world.messages.bustup.live(),
                0,
                "phonobox exit must release its explicit portrait"
            );
            assert!(
                !world.actors.iter().any(|actor| actor.clone_of.is_some()),
                "phonobox exit must leave no orphan portrait actors"
            );
            eprintln!(
                "PHONO PASS tick={} record={record} digest={}",
                session.tick().0,
                session.last_digest()
            );
            return Ok(());
        }
        if let Some(input) = input {
            session.push_window_input(input);
        }
        pad.sample(true, held, [128; 4], [0; 12]);
        session.set_pad_state(pad);
        session.run()?;
        if let Some(frame) = session
            .world()
            .dissolve_frame
            .filter(|frame| frame.capture_pending)
        {
            session.set_dissolve_capture_ready(frame.id);
        }
    }
    Err(io::Error::other(format!(
        "phonobox route incomplete: {last}"
    )))
}
