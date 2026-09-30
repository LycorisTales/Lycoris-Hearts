use super::*;
#[test]
fn native_fourth_card_uses_eight_draws_then_returns_generated_face_result() {
    // A retained RNG state selects face2 three times; final candidate0 wins.
    let mut table = [0; 56];
    table[2] = 2;
    table[3] = 2;
    table[4] = 2;
    let mut random = EngineRandom::from_state(table, 1).expect("native RNG state");
    let mut window = LotteryWindow::default();
    assert_eq!(window.result, -1, "START does not frame the native card");
    let initial_rng = random.state();
    assert_eq!(window.start(false, &mut random), LotteryEffects::default());
    assert_eq!(random.state(), initial_rng, "START consumes no RNG");
    assert!(window.send(11));
    let opened = window.start(false, &mut random);
    assert!(opened.played);
    assert_eq!(opened.sound, Some(LotterySound::Open));
    assert_eq!(
        window.start(false, &mut random),
        LotteryEffects::default(),
        "repeated OPEN cannot reinitialize"
    );
    window.run(11.0, None, &mut random);
    window.run(1.0, Some(WindowInput::Cancel), &mut random);
    assert_eq!(window.revealed, 0, "Lottery has no cancel arm");
    for _ in 0..4 {
        assert_eq!(
            window
                .run(1.0, Some(WindowInput::Confirm), &mut random)
                .sound,
            Some(LotterySound::Reveal)
        );
        window.run(21.0, None, &mut random);
    }
    assert_eq!(
        random.state().1,
        12,
        "three ordinary plus eight fourth-card draws"
    );
    assert_eq!(window.faces, [2; 4]);
    let outcome = window.run(1.0, Some(WindowInput::Confirm), &mut random);
    assert!(outcome.won);
    assert_eq!(window.result, 4);
    assert_eq!(window.phase, LotteryPhase::Hit);
    assert!(
        !window.run(36.0, None, &mut random).won,
        "counter emitted once"
    );
    window.run(11.0, None, &mut random);
    assert_eq!(window.phase, LotteryPhase::Finished);
    assert_eq!(window.result, -1, "closed card releases the script wait");
}

#[test]
fn losing_round_publishes_outcome_until_exit_then_can_open_again() {
    let mut table = [0; 56];
    table[3] = 1;
    let mut random = EngineRandom::from_state(table, 1).unwrap();
    let mut window = LotteryWindow::default();
    window.send(11);
    assert!(window.start(false, &mut random).played);
    window.run(11.0, None, &mut random);
    for _ in 0..4 {
        window.run(1.0, Some(WindowInput::Confirm), &mut random);
        window.run(21.0, None, &mut random);
    }
    let outcome = window.run(1.0, Some(WindowInput::Confirm), &mut random);
    assert_eq!(outcome.sound, Some(LotterySound::Lose));
    assert!(!outcome.won);
    assert_eq!(window.result, 1);
    window.run(10.0, None, &mut random);
    assert_eq!(window.result, 1, "retain outcome while exit is moving");
    window.run(1.0, None, &mut random);
    assert_eq!(window.result, -1, "script may now restore field control");
    assert!(!window.has_drawable());
    assert!(!window.accepting_input());
    window.send(11);
    assert!(window.start(false, &mut random).played);
    assert_eq!(window.result, 0);
    assert_eq!(window.phase, LotteryPhase::Entering);
    assert_eq!(window.revealed, 0);
}
