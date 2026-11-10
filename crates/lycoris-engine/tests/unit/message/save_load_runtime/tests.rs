use super::super::super::window::{Overlay, message};
use super::super::WindowRuntime;
use super::*;
#[test]
fn manager_dispatches_save_load_sounds_once_and_restores_pending_completion() -> io::Result<()> {
    use super::super::super::window::WindowSeReason;
    let mut manager = WindowRuntime::default();
    manager.set_overlay_running(Overlay::Title, true);
    assert!(manager.send(0, 19, message::START, None));
    let catalog = manager.save_load_request().unwrap();
    manager.complete_save_load_catalog(catalog.sequence, Ok([SlotKind::Ready; 99]))?;
    for (tick, button) in [(1, model::PAD_CONFIRM), (2, model::PAD_CONFIRM)] {
        let sequence = manager.save_load_snapshot().unwrap().animation_sequence;
        manager.set_save_load_animation_settled(sequence, true)?;
        manager.set_save_load_pad(button, 0);
        manager.run(tick, 1.0, None, None);
        let sounds = manager.take_sounds();
        assert_eq!(sounds.len(), 1);
        assert_eq!(
            (
                sounds[0].1,
                sounds[0].2.bank,
                sounds[0].2.id,
                sounds[0].2.reason
            ),
            (19, 0, 1, WindowSeReason::CampDecide)
        );
        assert!(manager.take_sounds().is_empty());
    }
    assert!(matches!(
        manager.save_load_snapshot().unwrap().model.state(),
        State::ConfirmClosing { .. }
    ));
    manager.run(3, 1.0, None, None);
    assert!(manager.save_load_request().is_none());
    assert!(manager.take_sounds().is_empty());
    let sequence = manager.save_load_snapshot().unwrap().animation_sequence;
    manager.set_save_load_animation_settled(sequence, true)?;
    manager.run(4, 1.0, None, None);
    let request = manager.save_load_request().unwrap();
    assert_eq!(request.kind, SaveLoadHostRequestKind::Load { slot: 1 });
    manager.complete_save_load_io(request.sequence, Ok(()))?;
    assert_eq!(
        manager.save_load_snapshot().unwrap().model.pending_sounds(),
        &[model::Sound::Complete]
    );
    let checkpoint = manager.clone();
    let mut before = Vec::new();
    manager
        .save_load_snapshot()
        .unwrap()
        .fold_digest(|v| before.push(v));
    manager.run(5, 1.0, None, None);
    let sounds = manager.take_sounds();
    assert_eq!(sounds.len(), 1);
    assert_eq!(
        (sounds[0].2.bank, sounds[0].2.id, sounds[0].2.reason),
        (0, 4, WindowSeReason::SaveLoadComplete)
    );
    manager.run(6, 1.0, None, None);
    assert!(manager.take_sounds().is_empty());
    manager = checkpoint;
    let mut restored = Vec::new();
    manager
        .save_load_snapshot()
        .unwrap()
        .fold_digest(|v| restored.push(v));
    assert_eq!(before, restored);
    manager.run(5, 1.0, None, None);
    assert_eq!(manager.take_sounds(), sounds);
    manager.run(6, 1.0, None, None);
    assert!(manager.take_sounds().is_empty());
    assert!(
        manager
            .complete_save_load_io(request.sequence, Ok(()))
            .is_err()
    );
    manager.run(7, 1.0, None, None);
    assert!(manager.take_sounds().is_empty());
    Ok(())
}
#[test]
fn completed_load_close_advances_without_pad_and_preserves_result_choice() -> io::Result<()> {
    for (down_count, expected_result) in [(0, Some(2)), (1, Some(3)), (2, None)] {
        let mut window = SaveLoadRuntime::new(Mode::Load, 11);
        let catalog = window.pending.unwrap().sequence;
        let mut slots = [SlotKind::Empty; 99];
        slots[0] = SlotKind::Ready;
        let mut completed = [false; 99];
        completed[0] = true;
        window.complete_catalog_with_completed(catalog, Ok(slots), completed)?;
        window.complete_animation(window.animation_sequence, true)?;
        window.run(model::PAD_CONFIRM, 0);
        assert!(matches!(window.model.state(), State::CompletedLoad { .. }));
        for _ in 0..down_count {
            window.complete_animation(window.animation_sequence, true)?;
            window.run(model::PAD_DOWN, 0);
        }
        window.complete_animation(window.animation_sequence, true)?;
        window.run(model::PAD_CONFIRM, 0);
        assert!(matches!(
            window.model.state(),
            State::CompletedLoadClosing { .. }
        ));
        assert!(!window.accepting_input());
        window.run(0, 0);
        assert!(window.pending.is_none(), "source84 has not completed");
        window.complete_animation(window.animation_sequence, true)?;
        window.run(0, 0);
        if let Some(result) = expected_result {
            let load = window.pending.unwrap();
            assert_eq!(load.kind, SaveLoadHostRequestKind::Load { slot: 1 });
            window.complete_io(load.sequence, Ok(()))?;
            window.complete_animation(window.animation_sequence, true)?;
            window.run(model::PAD_CONFIRM, 0);
            assert_eq!(
                window.pending.unwrap().kind,
                SaveLoadHostRequestKind::Close { result }
            );
            assert_eq!(
                window.result, 0,
                "manager fade acknowledgement still owns transition"
            );
            window.complete_close(window.pending.unwrap().sequence)?;
            assert_eq!(window.result, result);
        } else {
            assert_eq!(window.model.state(), &State::Select);
            assert!(
                window.pending.is_none(),
                "Cancel cannot issue IO or manager close"
            );
        }
    }
    Ok(())
}
#[test]
fn field_bgm_captures_once_and_resumes_original_bank_only_for_ordinary_exit() -> io::Result<()> {
    use crate::world::AudioRequestKind;
    for result in [1, 2, 3] {
        let mut window = SaveLoadRuntime::new(Mode::Save, 8);
        assert_eq!(
            window.take_field_bgm_requests(Some(2)),
            vec![AudioRequestKind::BgmPause { bank: 2, fade: 60 }]
        );
        assert_eq!(window.captured_bgm_bank, Some(2));
        assert!(window.take_field_bgm_requests(Some(0)).is_empty());
        // Exercise the real sequence-checked close-completion boundary.
        window.request(SaveLoadHostRequestKind::Close { result });
        let sequence = window.pending.unwrap().sequence;
        assert!(window.complete_close(sequence + 1).is_err());
        assert!(window.take_field_bgm_requests(Some(0)).is_empty());
        window.complete_close(sequence)?;
        let expected = if result == 1 {
            vec![AudioRequestKind::BgmPlay { bank: 2 }]
        } else {
            Vec::new()
        };
        assert_eq!(window.take_field_bgm_requests(Some(0)), expected);
        assert!(window.take_field_bgm_requests(Some(1)).is_empty());
        let mut restored = window.clone();
        assert!(restored.take_field_bgm_requests(Some(1)).is_empty());
        assert_eq!(restored.captured_bgm_bank, Some(2));
    }
    Ok(())
}
fn press(window: &mut SaveLoadRuntime, button: u16) {
    window.animation_settled = true;
    window.run(button, 0);
}
#[test]
fn failed_catalog_acknowledgement_requests_fresh_enumeration() {
    let mut window = SaveLoadRuntime::new(Mode::Save, 8);
    let initial = window.pending.unwrap();
    window
        .complete_catalog(initial.sequence, Err("read failed".into()))
        .unwrap();
    press(&mut window, model::PAD_CONFIRM);
    assert_eq!(window.model.state(), &State::Reading);
    let retry = window.pending.unwrap();
    assert_eq!(retry.kind, SaveLoadHostRequestKind::ReadCatalog);
    assert_ne!(retry.sequence, initial.sequence);
    assert!(
        window
            .complete_catalog(initial.sequence, Ok([SlotKind::Empty; 99]))
            .is_err()
    );
    window
        .complete_catalog(retry.sequence, Ok([SlotKind::Ready; 99]))
        .unwrap();
    press(&mut window, model::PAD_CONFIRM);
    assert!(matches!(
        window.model.state(),
        State::Confirm {
            action: model::Confirmation::Overwrite,
            ..
        }
    ));
}
#[test]
fn save_io_and_exit_wait_for_distinct_acknowledgements() {
    let mut window = SaveLoadRuntime::new(Mode::Save, 1);
    let catalog = window.pending.unwrap();
    assert!(window.complete_io(catalog.sequence, Ok(())).is_err());
    assert_eq!(window.pending, Some(catalog));
    window
        .complete_catalog(catalog.sequence, Ok([SlotKind::Empty; 99]))
        .unwrap();
    window.run(model::PAD_CONFIRM, 0);
    assert_eq!(
        window.model.state(),
        &State::Select,
        "input waits for actual animation receipt"
    );
    press(&mut window, model::PAD_CONFIRM);
    press(&mut window, model::PAD_UP);
    press(&mut window, model::PAD_CONFIRM);
    assert!(matches!(window.model.state(), State::ConfirmClosing { .. }));
    assert!(!window.accepting_input());
    assert!(window.pending.is_none());
    window.run(0, 0);
    assert!(window.pending.is_none(), "source34 must finish before IO");
    window
        .complete_animation(window.animation_sequence, true)
        .unwrap();
    window.run(0, 0);
    let save = window.pending.unwrap();
    assert_eq!(
        save.kind,
        SaveLoadHostRequestKind::Save {
            slot: 1,
            overwrite: false
        }
    );
    let checkpoint = window.clone();
    for _ in 0..100 {
        window.run(model::PAD_CONFIRM, model::PAD_DOWN);
    }
    assert_eq!(window, checkpoint, "no timer manufactures IO completion");
    assert!(window.complete_io(catalog.sequence, Ok(())).is_err());
    window.complete_io(save.sequence, Ok(())).unwrap();
    assert_eq!(window.result, 0);
    press(&mut window, model::PAD_CONFIRM);
    press(&mut window, model::PAD_CANCEL);
    let close = window.pending.unwrap();
    assert_eq!(close.kind, SaveLoadHostRequestKind::Close { result: 1 });
    assert_eq!(window.result, 0, "exit waits for real fade");
    window.complete_close(close.sequence).unwrap();
    assert_eq!(window.result, 1);
}
#[test]
fn field_factory_publishes_pending_request_and_rejects_old_window_reply() {
    let mut manager = WindowRuntime::default();
    manager.set_overlay_running(Overlay::Field, true);
    assert!(manager.send(0, 19, message::START, None));
    let request = manager.save_load_request().unwrap();
    assert_eq!(manager.publish().save_load.unwrap().pending, Some(request));
    assert!(manager.send(0, 19, message::STOP, None));
    assert!(manager.send(1, 19, message::START, None));
    assert!(
        manager
            .complete_save_load_catalog(request.sequence, Ok([SlotKind::Empty; 99]))
            .is_err()
    );
    assert_ne!(
        manager.save_load_request().unwrap().sequence,
        request.sequence
    );
    assert_eq!(
        manager.publish().save_load.unwrap().model.mode(),
        Mode::Save
    );
}
#[test]
fn memory_card_reads_the_words_and_leaves_the_press_for_a_later_window() -> io::Result<()> {
    // Field_McWindow::CMemoryCardWindowManager::winRun USA3AEA60..3AEAD4
    // copies the pad words and clears none, so the mission list opened after
    // it acts on the same press. Each Run also passes the semantic input the
    // session derives from those words.
    use crate::message::mission_window::MissionRow;
    use crate::message::window::{WindowInput, WindowProcessState};
    use crate::pad::{CROSS, DOWN};
    let mut manager = WindowRuntime::default();
    manager.set_overlay_running(Overlay::Field, true);
    assert!(manager.send(0, 19, message::START, None));
    let catalog = manager.save_load_request().unwrap();
    manager.complete_save_load_catalog(catalog.sequence, Ok([SlotKind::Ready; 99]))?;
    assert!(manager.send(0, 1, message::START, None));
    let rows: Vec<_> = (1..=4)
        .map(|mission| MissionRow { mission, status: 1 })
        .collect();
    manager.set_mission_session(&rows, 0);
    assert!(manager.send(0, 1, message::OPEN, None));
    manager.run(1, 9.0, None, None);
    let settle = |manager: &mut WindowRuntime| -> io::Result<()> {
        let sequence = manager.save_load_snapshot().unwrap().animation_sequence;
        manager.set_save_load_animation_settled(sequence, true)
    };
    let mission_cursor = |manager: &WindowRuntime| match &manager.get(1).unwrap().state {
        WindowProcessState::Mission(window) => (window.cursor, window.focus),
        _ => panic!("window 1 is the mission manager"),
    };
    let slot =
        |manager: &WindowRuntime| manager.save_load_snapshot().unwrap().model.selected_slot();
    // (a) One fresh Down moves both cursors; before, the memory card took the
    // Run's input whenever the words were non-zero.
    settle(&mut manager)?;
    manager.set_save_load_pad(DOWN, DOWN);
    manager.run(2, 1.0, Some(WindowInput::Down), None);
    assert_eq!(slot(&manager), 2);
    assert_eq!(mission_cursor(&manager).0, 1);
    // (c) A held Down repeats on the repeat word.
    settle(&mut manager)?;
    manager.set_save_load_pad(0, DOWN);
    manager.run(3, 1.0, Some(WindowInput::Down), None);
    assert_eq!(slot(&manager), 3);
    assert_eq!(mission_cursor(&manager).0, 2);
    // (b) A new Cross drops the same-Run Down in both (UpdatePadData
    // 31F7D8, CCampCursor::Run 31EF60..31EF78).
    settle(&mut manager)?;
    manager.set_save_load_pad(CROSS | DOWN, CROSS | DOWN);
    manager.run(4, 1.0, Some(WindowInput::Confirm), None);
    assert_eq!(slot(&manager), 3);
    assert!(matches!(
        manager.save_load_snapshot().unwrap().model.state(),
        State::Confirm {
            action: model::Confirmation::Overwrite,
            ..
        }
    ));
    assert_eq!(
        mission_cursor(&manager),
        (2, crate::message::mission_window::MissionFocus::TakeAsk)
    );
    // (d) The memory card takes no semantic input: a queued press with idle
    // words still reaches the window after it.
    let mut queued = manager.clone();
    assert!(queued.send(5, 1, message::STOP, None));
    assert!(queued.send(5, 1, message::START, None));
    queued.set_mission_session(&rows, 0);
    assert!(queued.send(5, 1, message::OPEN, None));
    queued.run(6, 9.0, None, None);
    queued.run(7, 1.0, Some(WindowInput::Down), None);
    assert_eq!(mission_cursor(&queued).0, 1);
    Ok(())
}
