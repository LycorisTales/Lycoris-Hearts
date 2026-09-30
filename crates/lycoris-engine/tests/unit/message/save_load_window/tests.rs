use super::*;
fn press(button: u16) -> Input {
    Input {
        pressed: button,
        animation_settled: true,
        ..Input::default()
    }
}
fn window(mode: Mode) -> SaveLoadWindow {
    let mut w = SaveLoadWindow::new(mode, 1).unwrap();
    w.set_catalog([SlotKind::Empty; 99]).unwrap();
    w
}
#[test]
fn ordinary_confirmation_exit_and_semantic_sounds_wait_for_real_completion() -> io::Result<()> {
    let mut w = window(Mode::Save);
    w.input(press(PAD_CONFIRM))?;
    assert_eq!(w.take_sounds(), vec![Sound::Decide]);
    w.input(press(PAD_CONFIRM))?; // No still means native OK sound.
    assert_eq!(w.take_sounds(), vec![Sound::Decide]);
    assert!(matches!(
        w.state(),
        State::ConfirmClosing { yes: false, .. }
    ));
    w.input(Input::default())?;
    assert!(matches!(w.state(), State::ConfirmClosing { .. }));
    w.input(press(0))?;
    assert_eq!(w.state(), &State::Select);
    assert!(w.take_sounds().is_empty());
    w.input(press(PAD_CONFIRM))?;
    w.take_sounds();
    w.input(press(PAD_UP))?;
    assert_eq!(w.take_sounds(), vec![Sound::Cursor]);
    w.input(press(PAD_UP))?;
    assert!(w.take_sounds().is_empty());
    w.input(press(PAD_CONFIRM))?;
    w.take_sounds();
    assert_eq!(
        w.input(press(0))?,
        Some(Request::Save {
            slot: 1,
            overwrite: false
        })
    );
    w.complete(Ok(()))?;
    assert_eq!(w.take_sounds(), vec![Sound::Complete]);
    w.input(press(PAD_CONFIRM))?;
    assert_eq!(w.take_sounds(), vec![Sound::Decide]);
    let mut load = window(Mode::Load);
    load.input(press(PAD_CONFIRM))?;
    assert_eq!(load.take_sounds(), vec![Sound::Warning]);
    Ok(())
}
#[test]
fn completed_load_choices_wait_for_source_close_before_io() -> io::Result<()> {
    let mut w = window(Mode::Load);
    w.slots[0] = SlotKind::Ready;
    w.completed_slots[0] = true;
    w.input(press(PAD_CONFIRM))?;
    assert_eq!(
        w.state(),
        &State::CompletedLoad {
            choice: LoadChoice::Continue
        }
    );
    assert_eq!(w.prompt_id(), Some(38));
    w.input(press(PAD_DOWN))?;
    assert_eq!(w.prompt_id(), Some(37));
    assert_eq!(w.input(press(PAD_CONFIRM))?, None);
    assert_eq!(w.input(Input::default())?, None);
    assert_eq!(w.input(press(0))?, Some(Request::Load { slot: 1 }));
    assert_eq!(w.load_choice(), LoadChoice::StrongFromStart);
    Ok(())
}
#[test]
fn completed_cancel_returns_to_rows_without_loading() -> io::Result<()> {
    let mut w = window(Mode::Load);
    w.slots[0] = SlotKind::Ready;
    w.completed_slots[0] = true;
    w.input(press(PAD_CONFIRM))?;
    w.input(press(PAD_UP))?;
    assert_eq!(
        w.state(),
        &State::CompletedLoad {
            choice: LoadChoice::Continue
        }
    );
    w.input(press(PAD_CANCEL))?;
    assert_eq!(w.input(press(0))?, None);
    assert_eq!(w.state(), &State::Select);
    Ok(())
}
#[test]
fn save_requires_confirmation_and_host_completion() -> io::Result<()> {
    let mut w = window(Mode::Save);
    assert_eq!(w.input(press(PAD_CONFIRM))?, None);
    assert_eq!(
        w.state(),
        &State::Confirm {
            action: Confirmation::NewSave,
            yes: false
        }
    );
    w.input(press(PAD_UP))?;
    assert_eq!(w.input(press(PAD_CONFIRM))?, None);
    assert_eq!(w.input(Input::default())?, None);
    assert_eq!(
        w.input(press(0))?,
        Some(Request::Save {
            slot: 1,
            overwrite: false
        })
    );
    assert_eq!(w.input(press(PAD_CONFIRM))?, None);
    assert_eq!(w.state(), &State::Busy);
    w.complete(Ok(()))?;
    assert_eq!(w.prompt_id(), Some(8));
    w.finish_notice()?;
    assert_eq!(w.input(press(PAD_CANCEL))?, Some(Request::Cancel));
    Ok(())
}
#[test]
fn unsaved_cancel_warns_and_no_returns_to_rows() -> io::Result<()> {
    let mut w = window(Mode::Save);
    w.input(press(PAD_CANCEL))?;
    assert_eq!(w.prompt_id(), Some(9));
    w.input(press(PAD_CONFIRM))?;
    w.input(press(0))?;
    assert_eq!(w.state(), &State::Select);
    Ok(())
}
#[test]
fn boundary_repeat_does_not_wrap_but_fresh_press_does() -> io::Result<()> {
    let mut w = window(Mode::Load);
    w.input(Input {
        repeated: PAD_UP,
        animation_settled: true,
        ..Input::default()
    })?;
    assert_eq!(w.selected_slot(), 1);
    w.input(press(PAD_UP))?;
    assert_eq!(w.visible_slots(), 96..=99);
    assert_eq!(w.selected_slot(), 99);
    w.input(press(PAD_DOWN))?;
    assert_eq!(w.visible_slots(), 1..=4);
    Ok(())
}
#[test]
fn load_empty_refuses_and_ready_defaults_yes() -> io::Result<()> {
    let mut w = window(Mode::Load);
    assert_eq!(w.input(press(PAD_CONFIRM))?, None);
    assert_eq!(w.state(), &State::Select);
    w.slots[0] = SlotKind::Ready;
    w.input(press(PAD_CONFIRM))?;
    assert_eq!(
        w.state(),
        &State::Confirm {
            action: Confirmation::Load,
            yes: true
        }
    );
    assert_eq!(w.input(press(PAD_CONFIRM))?, None);
    assert_eq!(w.input(press(0))?, Some(Request::Load { slot: 1 }));
    w.complete(Err("read failed".into()))?;
    assert!(matches!(w.state(), State::Error(_)));
    w.finish_notice()?;
    assert_eq!(w.state(), &State::Select);
    Ok(())
}
#[test]
fn pages_preserve_row_and_require_fresh_press_to_wrap() -> io::Result<()> {
    let mut w = window(Mode::Load);
    w.input(press(PAD_DOWN))?;
    w.input(press(PAD_PAGE_NEXT))?;
    assert_eq!((w.first_visible_slot(), w.selected_slot()), (5, 6));
    w.first = 96;
    w.selected = 97;
    let repeat = Input {
        repeated: PAD_PAGE_NEXT,
        animation_settled: true,
        ..Input::default()
    };
    w.input(repeat)?;
    assert_eq!(w.selected_slot(), 99);
    w.input(repeat)?;
    assert_eq!(w.selected_slot(), 99);
    w.input(press(PAD_PAGE_NEXT))?;
    assert_eq!((w.first_visible_slot(), w.selected_slot()), (1, 1));
    w.input(press(PAD_PAGE_PREV))?;
    assert_eq!((w.first_visible_slot(), w.selected_slot()), (96, 99));
    w.first = 2;
    w.selected = 4;
    w.input(press(PAD_PAGE_PREV))?;
    assert_eq!((w.first_visible_slot(), w.selected_slot()), (1, 3));
    w.input(press(PAD_PAGE_PREV))?;
    assert_eq!(w.selected_slot(), 1);
    Ok(())
}
#[test]
fn load_and_error_notices_require_confirm() -> io::Result<()> {
    let mut w = window(Mode::Load);
    w.state = State::Success;
    w.input(press(PAD_CANCEL))?;
    assert_eq!(w.state(), &State::Success);
    w.input(press(PAD_CONFIRM))?;
    assert_eq!(w.state(), &State::Exit);
    let mut w = window(Mode::Save);
    w.state = State::Error("failed".into());
    w.input(press(PAD_CANCEL))?;
    assert!(matches!(w.state(), State::Error(_)));
    w.input(press(PAD_CONFIRM))?;
    assert_eq!(w.state(), &State::Select);
    w.state = State::Success;
    w.input(press(PAD_CANCEL))?;
    assert_eq!(w.state(), &State::Select);
    Ok(())
}
#[test]
fn failed_catalog_never_admits_empty_slot_saves() -> io::Result<()> {
    let mut w = SaveLoadWindow::new(Mode::Save, 1)?;
    w.reading_failed("enumeration failed".into())?;
    assert!(!w.catalog_available());
    w.input(press(PAD_CONFIRM))?;
    assert_eq!(w.state(), &State::Reading);
    assert_eq!(w.input(press(PAD_CONFIRM))?, None);
    let mut slots = [SlotKind::Empty; 99];
    slots[0] = SlotKind::Ready;
    w.set_catalog(slots)?;
    assert!(w.catalog_available());
    w.input(press(PAD_CONFIRM))?;
    assert_eq!(
        w.state(),
        &State::Confirm {
            action: Confirmation::Overwrite,
            yes: false
        }
    );
    Ok(())
}
#[test]
fn moving_animation_blocks_input_and_slot_zero_is_invalid() {
    let mut w = window(Mode::Save);
    w.input(Input {
        pressed: PAD_CONFIRM,
        ..Input::default()
    })
    .unwrap();
    assert_eq!(w.state(), &State::Select);
    assert!(SaveLoadWindow::new(Mode::Save, 0).is_err());
}
