use super::*;
#[test]
fn fourth_card_uses_eight_draws_then_returns_generated_face_result() {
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

/// The lottery card reads Cross from the new-press word, and only once the card
/// has settled.
#[test]
fn new_press_cross_reveals_a_settled_card() {
    let mut random = EngineRandom::from_seed(1);
    let mut window = LotteryWindow::default();
    assert!(window.send(11));
    assert!(window.start(false, &mut random).played);
    window.run_with_confirm(1.0, None, true, &mut random);
    assert_eq!(
        (window.phase, window.revealed),
        (LotteryPhase::Entering, 0),
        "no read while the card moves"
    );
    window.run_with_confirm(11.0, None, false, &mut random);
    assert_eq!(window.phase, LotteryPhase::Active);
    assert_eq!(
        window.run_with_confirm(1.0, None, true, &mut random).sound,
        Some(LotterySound::Reveal)
    );
    assert_eq!(window.revealed, 1);
}

/// A card deleted before its outcome plays on (entry, reveals) and, once
/// settled, goes without its exit; a hit card still plays its own. A delete
/// during the card's own exit changes nothing.
#[test]
fn a_deleted_card_plays_on_and_leaves_without_its_exit() {
    let open = |faces: [u32; 3]| {
        let mut table = [0; 56];
        table[2..5].copy_from_slice(&faces);
        let mut random = EngineRandom::from_state(table, 1).expect("native RNG state");
        let mut window = LotteryWindow::default();
        assert!(window.send(11));
        assert!(window.start(false, &mut random).played);
        (window, random)
    };
    let reveal_all = |window: &mut LotteryWindow, random: &mut EngineRandom| {
        for _ in 0..4 {
            window.run(1.0, Some(WindowInput::Confirm), random);
            window.run(21.0, None, random);
        }
        window.run(1.0, Some(WindowInput::Confirm), random);
    };
    for hit in [true, false] {
        let (mut window, mut random) = open(if hit { [2, 2, 2] } else { [0, 1, 0] });
        window.run(4.0, None, &mut random);
        assert!(window.send(12));
        assert_eq!(window.phase, LotteryPhase::Entering, "the entry plays on");
        window.run(7.0, None, &mut random);
        assert_eq!(window.phase, LotteryPhase::Active);
        reveal_all(&mut window, &mut random);
        if hit {
            assert_eq!(window.phase, LotteryPhase::Hit);
            window.run(36.0, None, &mut random);
            assert!(window.card_left(), "only the hit card plays its exit");
            assert_eq!(window.result, -1);
            window.run(11.0, None, &mut random);
        }
        assert_eq!((window.phase, window.result), (LotteryPhase::Finished, -1));
    }
    let (mut window, mut random) = open([0, 1, 0]);
    window.run(11.0, None, &mut random);
    reveal_all(&mut window, &mut random);
    assert_eq!((window.phase, window.result), (LotteryPhase::Exiting, 1));
    window.run(4.0, None, &mut random);
    assert!(window.send(12));
    assert_eq!(
        (window.phase, window.phase_clock(), window.card_left()),
        (LotteryPhase::Exiting, 4.0, false)
    );
}
