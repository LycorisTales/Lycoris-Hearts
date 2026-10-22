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
