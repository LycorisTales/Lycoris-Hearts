use super::*;
use CampCursorPoint::*;
use lycoris_engine::pad::CROSS;

fn drawn(tick: u64, page: CampPage, current: CampCursorPoint) -> CampTargets {
    CampTargets {
        tick,
        page,
        current: Some(current),
        ..CampTargets::default()
    }
}

/// Run `walk`, moving the drawn cursor one stop per D-pad press along
/// `stops` (a press of an unlisted button moves nothing); the presses seen.
fn run(walk: &mut Walk, page: CampPage, stops: &[CampCursorPoint], from: usize) -> Vec<u16> {
    let mut at = from;
    let mut presses = Vec::new();
    let mut held = 0;
    for tick in 0..400 {
        let Some(bits) = walk.update(&drawn(tick, page, stops[at]), tick) else {
            break;
        };
        if bits != 0 && held == 0 {
            presses.push(bits);
            if bits == DOWN && at + 1 < stops.len() {
                at += 1;
            } else if bits == UP && at > 0 {
                at -= 1;
            }
        }
        held = bits;
    }
    presses
}

#[test]
fn a_tap_walks_then_confirms_on_arrival() {
    let tags = [TopTag(1), TopTag(2), TopTag(3), TopTag(4)];
    let mut walk = Walk::new(
        Goal::Point {
            target: TopTag(3),
            then: None,
            confirm: CROSS,
        },
        CampPage::Top,
    );
    assert_eq!(run(&mut walk, CampPage::Top, &tags, 0), [DOWN, DOWN, CROSS]);
    let mut back = Walk::new(
        Goal::Point {
            target: TopTag(1),
            then: None,
            confirm: CROSS,
        },
        CampPage::Top,
    );
    assert_eq!(run(&mut back, CampPage::Top, &tags, 3), [UP, UP, UP, CROSS]);
}

#[test]
fn a_walk_that_cannot_arrive_never_confirms() {
    // A locked list: the cursor never moves.
    let mut stuck = Walk::new(
        Goal::Point {
            target: ItemsRow(5),
            then: None,
            confirm: CROSS,
        },
        CampPage::Items,
    );
    let presses = run(&mut stuck, CampPage::Items, &[ItemsRow(0)], 0);
    assert!(!presses.contains(&CROSS));
    assert_eq!(presses.len(), usize::from(STALL_CAP) + 1);
    // An absent stop is skipped over: the walk stops at the reversal.
    let mut skipped = Walk::new(
        Goal::Point {
            target: Personal(5),
            then: None,
            confirm: CROSS,
        },
        CampPage::PersonalStatus,
    );
    let presses = run(
        &mut skipped,
        CampPage::PersonalStatus,
        &[Personal(4), Personal(7)],
        0,
    );
    assert_eq!(presses, [DOWN]);
}

#[test]
fn a_page_change_ends_a_walk() {
    let mut walk = Walk::new(
        Goal::Point {
            target: TopTag(4),
            then: None,
            confirm: CROSS,
        },
        CampPage::Top,
    );
    assert_eq!(
        walk.update(&drawn(0, CampPage::Top, TopTag(1)), 0),
        Some(DOWN)
    );
    assert_eq!(walk.update(&drawn(2, CampPage::Top, TopTag(1)), 2), Some(0));
    assert_eq!(
        walk.update(&drawn(4, CampPage::Items, ItemsTab(0)), 4),
        None
    );
}

#[test]
fn steps_follow_each_window_axis() {
    assert_eq!(step(ItemsRow(3), ItemsTab(1)), Some(LEFT));
    assert_eq!(step(ItemsTab(1), ItemsRow(3)), Some(RIGHT));
    assert_eq!(step(LinkNavi(0), LinkNavi(3)), Some(DOWN));
    assert_eq!(step(LinkNavi(3), LinkNavi(0)), Some(LEFT));
    assert_eq!(step(TecRow(4), TecRow(1)), Some(UP));
    assert_eq!(step(TopTag(2), ItemsRow(1)), None);
    assert_eq!(step(ItemsCount(1), ItemsCount(10)), None);
}

#[test]
fn taps_hit_prompts_before_stops() {
    let row = |n: u8, y: f32| Stop {
        point: ItemsRow(n),
        then: None,
        rect: [-100.0, y, 200.0, 20.0],
    };
    let targets = CampTargets {
        current: Some(ItemsRow(0)),
        stops: vec![row(0, 0.0), row(1, 20.0), row(2, 40.0)],
        prompts: vec![Prompt {
            bits: lycoris_engine::pad::L1,
            rect: [-110.0, 18.0, 32.0, 32.0],
        }],
        ..CampTargets::default()
    };
    assert_eq!(
        targets.hit([50.0, 45.0], 8.0),
        Some(Hit::Stop(row(2, 40.0)))
    );
    assert_eq!(
        targets.hit([-100.0, 25.0], 8.0),
        Some(Hit::Prompt(lycoris_engine::pad::L1))
    );
    assert_eq!(targets.hit([50.0, 200.0], 8.0), None);
    assert_eq!(targets.row_height(), Some(20.0));
}
