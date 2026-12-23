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
fn catalog_error_waits_for_confirm_in_both_modes() -> io::Result<()> {
    for mode in [Mode::Save, Mode::Load] {
        let mut window = SaveLoadWindow::new(mode, 1)?;
        window.reading_failed("enumeration failed".into())?;
        assert_eq!(window.input(press(PAD_CANCEL))?, None);
        assert!(matches!(window.state(), State::Error(_)));
        assert_eq!(window.input(press(PAD_CONFIRM))?, None);
        assert_eq!(window.state(), &State::Reading);
        assert!(!window.catalog_available());
    }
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
/// The list opens on the game's own save, else the newest by date (the later
/// slot on a tie), whatever slot numbers the saves use.
#[test]
fn list_opens_on_own_or_newest_save() {
    let stamp = |slot, header_crc, saved_at| SaveStamp {
        slot,
        header_crc,
        saved_at,
    };
    let saves = [
        stamp(3, Some(0xaaaa), 300),
        stamp(42, Some(0xbbbb), 900),
        stamp(7, None, 500),
        stamp(60, Some(0xcccc), 900),
    ];
    assert_eq!(opening_slot(&saves, None), Some(60));
    assert_eq!(opening_slot(&saves, Some(0xaaaa)), Some(3));
    assert_eq!(opening_slot(&saves, Some(0x1234)), Some(60));
    assert_eq!(opening_slot(&[], Some(0xaaaa)), None);

    let mut w = window(Mode::Load);
    w.open_on(60);
    assert_eq!((w.selected_slot(), w.first_visible_slot()), (60, 57));
    w.open_on(2);
    assert_eq!((w.selected_slot(), w.first_visible_slot()), (2, 1));
    w.open_on(99);
    assert_eq!((w.selected_slot(), w.first_visible_slot()), (99, 96));
}
