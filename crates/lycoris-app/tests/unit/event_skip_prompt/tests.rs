use super::*;

fn input(enabled: bool, available: bool, square: bool, now: Instant) -> PromptInput {
    PromptInput {
        enabled,
        available,
        square,
        now,
    }
}

/// A prompt whose scene has held control long enough to offer it at `start`.
fn offered(start: Instant) -> EventSkipPrompt {
    let mut prompt = EventSkipPrompt::default();
    prompt.update(input(true, true, false, start - SETTLE));
    prompt.update(input(true, true, false, start));
    prompt
}

#[test]
fn the_prompt_waits_for_the_scene_to_settle_and_fades_in() {
    let start = Instant::now();
    let mut prompt = EventSkipPrompt::default();
    assert!(!prompt.update(input(true, true, false, start)));
    assert!(!prompt.offered());
    // Control lost and regained starts the wait again.
    prompt.update(input(
        true,
        false,
        false,
        start + Duration::from_millis(100),
    ));
    prompt.update(input(true, true, false, start + Duration::from_millis(200)));
    prompt.update(input(true, true, false, start + Duration::from_millis(400)));
    assert!(!prompt.offered());
    let shown = start + Duration::from_millis(500);
    prompt.update(input(true, true, false, shown));
    assert!(prompt.offered());
    assert_eq!(prompt.alpha(shown), 0.0);
    assert_eq!(prompt.alpha(shown + Duration::from_millis(150)), 0.5);
    assert_eq!(prompt.alpha(shown + Duration::from_secs(1)), 1.0);
}

#[test]
fn the_prompt_shows_for_five_seconds_then_returns_on_square() {
    let start = Instant::now() + SETTLE;
    let mut prompt = offered(start);
    assert_eq!(prompt.alpha(start + Duration::from_secs(4)), 1.0);
    assert_eq!(prompt.alpha(start + Duration::from_secs(6)), 0.0);
    // A tap of Square brings it back for five seconds from the release.
    let tap = start + Duration::from_secs(10);
    assert!(!prompt.update(input(true, true, true, tap)));
    assert_eq!(prompt.alpha(tap), 0.0);
    let release = tap + Duration::from_secs(1);
    assert_eq!(prompt.alpha(release), 1.0);
    assert!(!prompt.update(input(true, true, false, release)));
    assert_eq!(prompt.progress(release), 0.0);
    assert_eq!(prompt.alpha(release + Duration::from_secs(4)), 1.0);
    assert_eq!(prompt.alpha(release + Duration::from_secs(6)), 0.0);
}

#[test]
fn a_completed_hold_asks_for_the_skip_once() {
    let start = Instant::now() + SETTLE;
    let mut prompt = offered(start);
    assert!(!prompt.update(input(true, true, true, start)));
    let half = start + Duration::from_millis(750);
    assert!(!prompt.update(input(true, true, true, half)));
    assert_eq!(prompt.progress(half), 0.5);
    let done = start + Duration::from_millis(1500);
    assert!(prompt.update(input(true, true, true, done)));
    assert!(!prompt.update(input(true, true, true, done + Duration::from_secs(1))));
    // Square held into a scene is not a press.
    let mut prompt = EventSkipPrompt::default();
    prompt.update(input(true, false, true, start));
    prompt.update(input(true, true, true, start));
    assert!(!prompt.update(input(true, true, true, start + Duration::from_secs(4))));
}

#[test]
fn a_menu_or_a_running_skip_hides_the_prompt_and_resets_the_hold() {
    let start = Instant::now() + SETTLE;
    let mut prompt = offered(start);
    prompt.update(input(true, true, true, start));
    prompt.update(input(false, true, true, start + Duration::from_secs(1)));
    assert_eq!(prompt.alpha(start + Duration::from_secs(1)), 0.0);
    assert!(!prompt.activate(start + Duration::from_secs(1)));
    assert!(!prompt.update(input(true, true, true, start + Duration::from_secs(5))));
}

#[test]
fn a_click_starts_the_skip_only_from_a_showing_prompt() {
    let start = Instant::now() + SETTLE;
    let mut prompt = offered(start);
    let hidden = start + Duration::from_secs(8);
    assert!(!prompt.activate(hidden));
    assert_eq!(prompt.alpha(hidden + Duration::from_secs(1)), 1.0);
    assert!(prompt.activate(hidden + Duration::from_secs(1)));
}

#[test]
fn the_cover_follows_the_status_both_ways() {
    let start = Instant::now();
    let mut cover = EventSkipCover::default();
    assert_eq!(cover.follow(true, start), 0.0);
    assert_eq!(cover.follow(true, start + Duration::from_secs(1)), 1.0);
    assert_eq!(cover.follow(false, start + Duration::from_secs(1)), 1.0);
    assert_eq!(cover.follow(false, start + Duration::from_secs(2)), 0.0);
    assert!(!cover.visible());
}
