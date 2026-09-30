use lycoris_engine::message::{
    OBI_RAMP_FULL, OBI_TRAVEL, OBI_WINDOW, ObiWindow,
    obi::{message, state},
};

#[test]
fn the_window_process_number_is_25() {
    assert_eq!(OBI_WINDOW, 0x19);
    assert_eq!(OBI_WINDOW, 25);
}

#[test]
fn the_constructor_leaves_a_visible_closed_band() {
    let mut obi = ObiWindow::default();
    assert!(!obi.running && obi.stage == 0);
    obi.start();
    assert!(obi.running);
    assert_eq!(obi.stage, 1);
    assert!(obi.visible());
    assert!(!obi.suspended());
    assert_eq!(obi.state, state::DOWN);
    assert_eq!(obi.ramp(), 0.0);
    assert!(!obi.open());
}

#[test]
fn raise_and_lower_are_guarded_by_the_low_bit_of_the_state_byte() {
    let mut obi = ObiWindow::default();
    obi.start();
    // Down: a lower does nothing, a raise starts one.
    assert!(obi.send(message::LOWER));
    assert_eq!(obi.state, state::DOWN);
    assert!(obi.send(message::RAISE));
    assert_eq!(obi.state, state::RAISING);
    // Raising: a second raise is ignored, a lower turns it round.
    assert!(obi.send(message::RAISE));
    assert_eq!(obi.state, state::RAISING);
    assert!(obi.send(message::LOWER));
    assert_eq!(obi.state, state::LOWERING);
    // Lowering has bit 0 clear, so a raise turns it round again.
    assert!(obi.send(message::RAISE));
    assert_eq!(obi.state, state::RAISING);
    // Settled up: a raise is ignored, a lower acts.
    obi.send(message::SET_HEIGHT);
    obi.run(1.0);
    assert_eq!(obi.state, state::UP);
    assert!(obi.send(message::RAISE));
    assert_eq!(obi.state, state::UP);
    assert!(obi.send(message::LOWER));
    assert_eq!(obi.state, state::LOWERING);
}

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
fn message_1004_snaps_the_ramp_to_the_live_states_end() {
    let mut obi = ObiWindow::default();
    obi.start();
    obi.send(message::RAISE);
    obi.send(message::SET_HEIGHT);
    assert_eq!(obi.ramp(), OBI_RAMP_FULL);
    obi.send(message::LOWER);
    obi.send(message::SET_HEIGHT);
    assert_eq!(obi.ramp(), 0.0);
    // State 0 and state 1 are left alone.
    obi.run(1.0);
    assert_eq!(obi.state, state::DOWN);
    obi.send(message::SET_HEIGHT);
    assert_eq!(obi.ramp(), 0.0);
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

#[test]
fn messages_3_and_4_move_the_visible_bit_alone() {
    let mut obi = ObiWindow::default();
    obi.start();
    obi.send(message::RAISE);
    obi.run(1.0);
    assert!(obi.send(message::HIDE));
    assert!(!obi.visible());
    assert_eq!(obi.ramp(), 1.0);
    // `OnHide` does not stop `Run`: only message 8 does.
    obi.run(1.0);
    assert_eq!(obi.ramp(), 2.0);
    assert!(obi.send(message::SHOW));
    assert!(obi.visible());
}

#[test]
fn the_node_offsets_are_runs_own_two_expressions() {
    let mut obi = ObiWindow::default();
    obi.start();
    assert_eq!(obi.node_offsets(), (-OBI_TRAVEL, OBI_TRAVEL));
    obi.send(message::RAISE);
    obi.send(message::SET_HEIGHT);
    assert_eq!(obi.node_offsets(), (0.0, 0.0));
    // Half way through the slide each bar is half a travel out.
    obi.send(message::LOWER);
    for _ in 0..4 {
        obi.run(1.0);
    }
    assert_eq!(obi.ramp(), 4.0);
    assert_eq!(obi.node_offsets(), (-OBI_TRAVEL / 2.0, OBI_TRAVEL / 2.0));
}

#[test]
fn an_unknown_message_is_refused() {
    let mut obi = ObiWindow::default();
    obi.start();
    let before = obi;
    assert!(!obi.send(7));
    assert!(!obi.send(1_000));
    assert_eq!(obi, before);
}

#[test]
fn the_window_status_byte_is_the_two_flag_bits_and_the_stage() {
    let mut obi = ObiWindow::default();
    obi.start();
    assert_eq!(obi.window_status(), 1 | (1 << 2));
    obi.send(message::SUSPEND);
    obi.send(message::HIDE);
    assert_eq!(obi.window_status(), 2 | (1 << 2));
}

/// `ObiState::drawable` is the state half of "is there a band": running,
/// shown, not suspended and off the floor.
#[test]
fn the_published_state_is_drawable_only_once_the_ramp_leaves_zero() {
    let mut obi = ObiWindow::default();
    assert!(!obi.publish().drawable());
    obi.start();
    assert!(!obi.publish().drawable());
    obi.send(message::RAISE);
    assert!(!obi.publish().drawable(), "the raise alone moves no ramp");
    obi.run(1.0);
    let published = obi.publish();
    assert!(published.drawable());
    assert_eq!(published.ramp, 1.0);
    assert_eq!(published.progress(), 0.125);
    assert!(!published.package_load_owned);
    obi.send(message::HIDE);
    assert!(!obi.publish().drawable());
}
