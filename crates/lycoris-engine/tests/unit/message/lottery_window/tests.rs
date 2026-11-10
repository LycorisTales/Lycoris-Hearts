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

/// CLotteryCard::Work USA391C1C..391C6C: Cross comes from the new-press word
/// (Radi+0x54E & 0x4000) and is read only once the card has settled.
#[test]
fn new_press_cross_reveals_a_settled_card() {
    let mut random = EngineRandom::from_seed(1);
    let mut window = LotteryWindow::default();
    assert!(window.send(11));
    assert!(window.start(false, &mut random).played);
    window.run_with_cross(1.0, None, true, &mut random);
    assert_eq!(
        (window.phase, window.revealed),
        (LotteryPhase::Entering, 0),
        "no read while the card moves"
    );
    window.run_with_cross(11.0, None, false, &mut random);
    assert_eq!(window.phase, LotteryPhase::Active);
    assert_eq!(
        window.run_with_cross(1.0, None, true, &mut random).sound,
        Some(LotterySound::Reveal)
    );
    assert_eq!(window.revealed, 1);
}
