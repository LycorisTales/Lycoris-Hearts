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
#[test]
fn absent_entry_bgm_is_not_replaced_by_music_started_inside_menu() -> io::Result<()> {
    let mut window = SaveLoadRuntime::new(Mode::Save, 9);
    assert!(window.take_field_bgm_requests(None).is_empty());
    assert_eq!(window.captured_bgm_bank, Some(-1));
    assert!(window.take_field_bgm_requests(Some(2)).is_empty());
    window.request(SaveLoadHostRequestKind::Close { result: 1 });
    window.complete_close(window.pending.unwrap().sequence)?;
    assert!(window.take_field_bgm_requests(Some(2)).is_empty());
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
fn cursor_and_page_changes_require_current_animation_completion() {
    let mut window = SaveLoadRuntime::new(Mode::Save, 4);
    let catalog = window.pending.unwrap().sequence;
    window
        .complete_catalog(catalog, Ok([SlotKind::Empty; 99]))
        .unwrap();
    let first = window.animation_sequence;
    window.complete_animation(first, true).unwrap();
    window.run(model::PAD_DOWN, 0);
    assert_eq!(window.model.selected_slot(), 2);
    assert!(!window.animation_settled);
    assert!(window.complete_animation(first, true).is_err());
    window.run(model::PAD_PAGE_NEXT, 0);
    assert_eq!(
        window.model.selected_slot(),
        2,
        "new page is blocked while cursor moves"
    );
    let second = window.animation_sequence;
    window.complete_animation(second, true).unwrap();
    window.run(model::PAD_PAGE_NEXT, 0);
    assert_eq!(window.model.selected_slot(), 6);
    assert_eq!(window.model.first_visible_slot(), 5);
    assert!(!window.animation_settled);
    assert!(window.complete_animation(second, true).is_err());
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
fn factory_uses_native_title_precedence_and_io_failure_stays_open() {
    let mut manager = WindowRuntime::default();
    manager.set_overlay_running(Overlay::Field, true);
    manager.set_overlay_running(Overlay::Title, true);
    manager.send(0, 19, message::START, None);
    let window = manager.save_load_mut().unwrap();
    assert_eq!(window.model.mode(), Mode::Load);
    let seq = window.pending.unwrap().sequence;
    window
        .complete_catalog(seq, Ok([SlotKind::Ready; 99]))
        .unwrap();
    press(window, model::PAD_CONFIRM);
    press(window, model::PAD_CONFIRM);
    assert!(window.pending.is_none());
    press(window, 0);
    let request = window.pending.unwrap();
    window
        .complete_io(request.sequence, Err("disk failure".into()))
        .unwrap();
    assert_eq!(window.model.state(), &State::Error("disk failure".into()));
    assert_eq!(window.result, 0);
    press(window, model::PAD_CANCEL);
    assert!(matches!(window.model.state(), State::Error(_)));
    press(window, model::PAD_CONFIRM);
    assert_eq!(window.model.state(), &State::Select);
}
