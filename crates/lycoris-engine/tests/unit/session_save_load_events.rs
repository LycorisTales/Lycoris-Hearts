//! Synthetic service-journal tests: catalog facts are supplied host observations,
//! never filesystem results fabricated as the game's behavior.
use super::*;
use crate::message::{
    save_load_window::SlotKind,
    window::{self, message},
};

fn session() -> io::Result<PlaybackSession> {
    let payload: Arc<[u8]> = [0x0144_5645u32, 0, 0, 0x0f, 0x0f, 0x0f, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>()
        .into();
    let prepared = PreparedEvent {
        identity: PreparedIdentity {
            source_revision: "service-journal-test".into(),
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
        payload,
        dependencies: Default::default(),
        discovery: Default::default(),
        diagnostics: vec![],
    };
    let mut session = PlaybackSession::start(
        prepared,
        Box::new(crate::world::NoAssets),
        SessionOptions::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1)),
    )?;
    session
        .world
        .messages
        .windows
        .set_overlay_running(window::Overlay::Field, true);
    assert!(
        session
            .world
            .messages
            .windows
            .send(0, 19, message::START, None)
    );
    session.record_inputs(true);
    Ok(session)
}

#[test]
fn catalog_service_fact_is_deferred_journalled_and_replayed() -> io::Result<()> {
    let mut session = session()?;
    let pending = session
        .world
        .messages
        .windows
        .save_load_request()
        .expect("catalog request");
    let mut slots = [SlotKind::Empty; 99];
    slots[0] = SlotKind::Ready;
    slots[98] = SlotKind::Damaged;
    let completed = std::array::from_fn(|index| index == 0);
    let event = SaveLoadHostEvent::Catalog {
        sequence: pending.sequence,
        result: Ok(slots),
        completed,
        saves: Vec::new(),
    };
    session.queue_save_load_event(event.clone())?;
    assert_eq!(
        session.world.messages.windows.save_load_request(),
        Some(pending),
        "queueing cannot mutate live window"
    );
    let outcome = session.run()?;
    assert!(session.world.messages.windows.save_load_request().is_none());
    assert_eq!(
        *session
            .world
            .messages
            .windows
            .save_load_snapshot()
            .unwrap()
            .model
            .completed_slots(),
        completed
    );
    let transcript = crate::session::test_replay::recorded(&mut session)?;
    assert_eq!(
        transcript.boundaries[0].save_load_events,
        vec![event.clone()]
    );
    let (mut session, _) =
        crate::session::test_replay::replay_to(self::session()?, &transcript, 0)?;
    assert_eq!(
        *session
            .world
            .messages
            .windows
            .save_load_snapshot()
            .unwrap()
            .model
            .completed_slots(),
        [false; 99]
    );
    assert_eq!(
        session.world.messages.windows.save_load_request(),
        Some(pending)
    );
    // The host answers the rewound request again at the same boundary.
    session.queue_save_load_event(event)?;
    let replay = session.run()?;
    assert_eq!(replay.digest, outcome.digest);
    assert!(session.world.messages.windows.save_load_request().is_none());
    assert_eq!(
        *session
            .world
            .messages
            .windows
            .save_load_snapshot()
            .unwrap()
            .model
            .completed_slots(),
        completed
    );
    Ok(())
}

/// The physical game-window masks must not change when a background
/// script's preceding condition check offered Circle instead.
#[test]
fn physical_message_box_buttons_ignore_script_decision_observations() -> io::Result<()> {
    use crate::message::window::{MessageBoxParam, WindowParam, box_kind, box_stage};
    use crate::pad::{CIRCLE, CROSS, Ps2PadState};
    for (button, expected_cursor) in [(CROSS, 0), (CIRCLE, 255)] {
        let mut session = session()?;
        session
            .world
            .messages
            .windows
            .send(0, 19, message::STOP, None);
        let param = WindowParam::MessageBox(MessageBoxParam {
            kind: box_kind::CHOICE_CANCELABLE,
            open_se_bank: 0xffff,
            ..MessageBoxParam::defaults()
        });
        assert!(
            session
                .world
                .messages
                .windows
                .send(0, 9, message::START, Some(&param))
        );
        assert!(
            session
                .world
                .messages
                .windows
                .send(0, 9, message::OPEN, None)
        );
        for _ in 0..22 {
            session.run()?;
        }
        assert_eq!(
            session
                .world
                .messages
                .windows
                .message_box_cursor_state()
                .unwrap()
                .stage,
            box_stage::ACTIVE
        );
        // begin_run latches the preceding script's observed decision masks.
        session.world.pad.decisions = CIRCLE;
        session.set_pad_state(Ps2PadState {
            held: button,
            pressed: button,
            ..Default::default()
        });
        session.run()?;
        assert_eq!(session.world.pad.last_decisions, CIRCLE);
        let window = session
            .world
            .messages
            .windows
            .message_box_cursor_state()
            .unwrap();
        assert_eq!(
            window.cursor, expected_cursor,
            "physical button {button:#06x}"
        );
        assert_ne!(window.stage, box_stage::ACTIVE);
    }
    Ok(())
}
