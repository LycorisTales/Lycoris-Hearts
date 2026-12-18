use super::*;

#[test]
fn disabling_retained_sound_after_a_terminal_fault_or_stop_is_idempotent() -> io::Result<()> {
    for failure in [None, Some("source stopped at its accepted cut".to_owned())] {
        let owner = RetainedTitleSound(Arc::new(Mutex::new(RetainedTitleSoundState {
            native: None,
            host_work: None,
            selected_clock_word: 0,
            paused: true,
            activity: DriverActivity::Stopped,
            failure: failure.clone(),
        })));
        for _ in 0..3 {
            owner.set_driver_activity(DriverActivity::Stopped)?;
        }
        assert_eq!(owner.0.lock().unwrap().failure, failure);
        assert!(owner.set_driver_activity(DriverActivity::Running).is_err());
        assert!(owner.set_driver_activity(DriverActivity::Held).is_err());
        owner.set_driver_activity(DriverActivity::Stopped)?;
        assert_eq!(owner.0.lock().unwrap().failure, failure);
    }
    Ok(())
}
