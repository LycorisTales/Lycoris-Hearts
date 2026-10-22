use super::*;

/// Pillarbox and letterbox, and the bars are equal on both sides — which
/// is what "centred" means and what the movie in fullscreen viewing was
/// not.
#[test]
fn the_picture_is_centred_and_the_two_bars_are_equal() {
    let area = vec2(1600.0, 900.0);
    let size = fit(area, 4.0 / 3.0);
    assert_eq!(size, vec2(1200.0, 900.0));
    let rect = Rect::from_center_size(Rect::from_min_size(pos2(0.0, 0.0), area).center(), size);
    assert!((rect.left() - (area.x - rect.right())).abs() < f32::EPSILON);
    assert!((rect.top() - (area.y - rect.bottom())).abs() < f32::EPSILON);

    let area = vec2(800.0, 900.0);
    let size = fit(area, 16.0 / 9.0);
    assert_eq!(size, vec2(800.0, 450.0));
    let rect = Rect::from_center_size(Rect::from_min_size(pos2(0.0, 0.0), area).center(), size);
    assert!((rect.top() - (area.y - rect.bottom())).abs() < f32::EPSILON);
}

/// Source cropping changes what the 3-D canvas samples, not the outer
/// rectangle that [`fit`] assigns to that canvas. Movies reuse the same
/// outer fit and own their multi-strip sampling in `movie_view`.
#[test]
fn source_cropping_does_not_change_the_outer_canvas() -> std::io::Result<()> {
    let area = vec2(1366.0, 700.0);
    for aspect in [4.0 / 3.0, 16.0 / 9.0] {
        let canvas = fit(area, aspect);
        // 3-D: the presenter's 1280x720 offscreen target with the picture
        // letterboxed inside it.
        let uv = content_uv([1280, 720], Some(content_rect(1280, 720, aspect)?));
        if (aspect - 16.0 / 9.0).abs() < 1e-6 {
            assert_eq!(uv, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)));
        } else {
            assert!(uv.left() > 0.0 && (uv.left() - (1.0 - uv.right())).abs() < 1e-6);
        }
        assert_eq!(canvas, fit(area, aspect));
    }
    Ok(())
}
