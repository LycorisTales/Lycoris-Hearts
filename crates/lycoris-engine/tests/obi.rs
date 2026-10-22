use lycoris_engine::message::{
    OBI_RAMP_FULL, ObiWindow,
    obi::{message, state},
};

#[test]
fn the_slide_is_eight_runs_up_and_eight_down() {
    let mut obi = ObiWindow::default();
    obi.start();
    obi.send(message::RAISE);
    let mut ramps = Vec::new();
    for _ in 0..10 {
        obi.run(1.0);
        ramps.push((obi.ramp(), obi.state));
    }
    assert_eq!(
        ramps,
        vec![
            (1.0, state::RAISING),
            (2.0, state::RAISING),
            (3.0, state::RAISING),
            (4.0, state::RAISING),
            (5.0, state::RAISING),
            (6.0, state::RAISING),
            (7.0, state::RAISING),
            (OBI_RAMP_FULL, state::UP),
            (OBI_RAMP_FULL, state::UP),
            (OBI_RAMP_FULL, state::UP),
        ]
    );
    obi.send(message::LOWER);
    let mut ramps = Vec::new();
    for _ in 0..9 {
        obi.run(1.0);
        ramps.push((obi.ramp(), obi.state));
    }
    assert_eq!(
        ramps,
        vec![
            (7.0, state::LOWERING),
            (6.0, state::LOWERING),
            (5.0, state::LOWERING),
            (4.0, state::LOWERING),
            (3.0, state::LOWERING),
            (2.0, state::LOWERING),
            (1.0, state::LOWERING),
            (0.0, state::LOWERING),
            (0.0, state::DOWN),
        ]
    );
}

#[test]
fn a_dropped_frame_advances_the_ramp_by_its_own_sync_count() {
    let mut obi = ObiWindow::default();
    obi.start();
    obi.send(message::RAISE);
    obi.run(2.0);
    assert_eq!(obi.ramp(), 2.0);
    obi.run(5.5);
    assert_eq!(obi.ramp(), 7.5);
    obi.run(0.5);
    assert_eq!(obi.ramp(), OBI_RAMP_FULL);
    assert_eq!(obi.state, state::UP);
}

#[test]
fn message_8_freezes_run_and_message_9_releases_it() {
    let mut obi = ObiWindow::default();
    obi.start();
    obi.send(message::RAISE);
    obi.run(1.0);
    assert_eq!(obi.ramp(), 1.0);
    obi.send(message::SUSPEND);
    assert!(obi.suspended());
    for _ in 0..20 {
        obi.run(1.0);
    }
    assert_eq!(obi.ramp(), 1.0);
    assert_eq!(obi.state, state::RAISING);
    obi.send(message::RESUME);
    obi.run(1.0);
    assert_eq!(obi.ramp(), 2.0);
}
