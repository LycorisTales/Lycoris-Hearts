use super::*;

#[test]
fn disabling_retained_sound_after_a_terminal_fault_or_stop_is_idempotent() -> io::Result<()> {
    for failure in [None, Some("source stopped at its accepted cut".to_owned())] {
        let owner = RetainedTitleSound(Arc::new(Mutex::new(RetainedTitleSoundState {
            native: None,
            host_work: None,
            selected_clock_word: 0,
            paused: true,
            driver_running: false,
            driver_held: false,
            failure: failure.clone(),
        })));
        for _ in 0..3 {
            owner.set_driver_activity(false, false)?;
        }
        assert_eq!(owner.0.lock().unwrap().failure, failure);
        assert!(owner.set_driver_activity(true, false).is_err());
        assert!(owner.set_driver_activity(false, true).is_err());
        owner.set_driver_activity(false, false)?;
        assert_eq!(owner.0.lock().unwrap().failure, failure);
    }
    Ok(())
}
