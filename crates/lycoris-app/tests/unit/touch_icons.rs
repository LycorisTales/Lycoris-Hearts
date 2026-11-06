use super::*;

#[test]
fn the_crosshair_is_drawn_in_the_pages_own_levels() {
    let brush = brush(&[85; TILE * TILE]);
    let glyph = crosshair(&brush);
    assert!(glyph.iter().all(|value| LEVELS.contains(value)));
    assert_ne!(glyph[16 * TILE + 16], 0, "centre dot");
    assert_ne!(glyph[16 * TILE + 3], 0, "left tick");
    assert_eq!(glyph[0], 0, "corner");
    assert_eq!(glyph[16 * TILE + 12], 0, "inside the ring");
    let icon = silhouette(&glyph).expect("a shape");
    assert_eq!(icon.len(), CELL * CELL);
}

#[test]
fn an_empty_tile_has_no_icon() {
    assert!(silhouette(&[0; TILE * TILE]).is_none());
    assert!(silhouette(&[39; TILE * TILE]).is_none());
}
