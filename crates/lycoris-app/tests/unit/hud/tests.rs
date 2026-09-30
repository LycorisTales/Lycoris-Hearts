use super::*;

/// Closed windows retain their last packet, but the HUD must display only
/// the currently open conversation.
#[test]
fn the_talk_packet_appears_only_while_the_window_is_open() {
    let open = "window open · packet 12 · revealed 4/31 · waiting false · portraits 1";
    let closed = "window closed · packet 12 · revealed 31/31 · waiting false · portraits 1";
    assert!(window_is_open(open));
    assert!(!window_is_open(closed));
    let facts = HudFacts {
        tick: Some(1),
        event: Some((500, 13)),
        map: None,
        message: Some(open),
        movie: None,
    };
    assert_eq!(lines(&facts).len(), 4);
    assert_eq!(lines(&facts)[3], open);
    let facts = HudFacts {
        message: Some(closed),
        ..facts
    };
    assert_eq!(lines(&facts).len(), 3);
}
