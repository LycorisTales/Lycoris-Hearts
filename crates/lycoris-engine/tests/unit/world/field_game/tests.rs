use super::*;

/// CharacterControlByJoyPad 3888E8..388944: a nonzero timer loses the sync
/// and stops at 0; a zero timer stays 0.
#[test]
fn lockout_timers_count_down_to_zero() {
    let mut game = FieldGame::default();
    game.talk_reaction_ended();
    assert_eq!((game.talk_wait, game.kick_wait), (48.0, 48.0));
    game.count_down(47.5);
    assert_eq!((game.talk_wait, game.kick_wait), (0.5, 0.5));
    game.count_down(1.0);
    assert_eq!((game.talk_wait, game.kick_wait), (0.0, 0.0));
    game.camp_mode_ended();
    assert_eq!((game.talk_wait, game.kick_wait), (0.0, 30.0));
}
