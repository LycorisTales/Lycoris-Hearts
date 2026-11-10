use super::*;

/// Landscape screens in pixels with their safe areas: notched and
/// island phones (side and home-bar insets), a home-button phone and an iPad;
/// and the band below a portrait phone's capped 8:9 picture (fit-to-window
/// plan §2.5).
fn screens() -> Vec<Screen> {
    let portrait = Screen {
        full: Rect::from_min_size(Pos2::ZERO, vec2(1179.0, 2556.0)),
        safe: Rect::from_min_max(pos2(0.0, 177.0), pos2(1179.0, 2454.0)),
        scale: 3.0,
        mirrored: false,
        size: 1.0,
    };
    let (_, band) = portrait.band_below(8.0 / 9.0).expect("a band");
    let bands = [false, true].map(|mirrored| Screen { mirrored, ..band });
    [
        // (points w, h, scale, insets left, right, top, bottom)
        (852.0, 393.0, 3.0, 59.0, 59.0, 0.0, 21.0),
        (956.0, 440.0, 3.0, 62.0, 62.0, 0.0, 21.0),
        (844.0, 390.0, 3.0, 47.0, 47.0, 0.0, 21.0),
        (667.0, 375.0, 2.0, 0.0, 0.0, 0.0, 0.0),
        (1194.0, 834.0, 2.0, 0.0, 0.0, 24.0, 20.0),
    ]
    .into_iter()
    .flat_map(|(w, h, scale, left, right, top, bottom)| {
        [false, true].map(|mirrored| Screen {
            full: Rect::from_min_size(Pos2::ZERO, vec2(w, h) * scale),
            safe: Rect::from_min_max(
                pos2(left * scale, top * scale),
                pos2((w - right) * scale, (h - bottom) * scale),
            ),
            scale,
            mirrored,
            size: 1.0,
        })
    })
    .chain(bands)
    .collect()
}

fn inside(screen: &Screen, circle: Circle) -> bool {
    let safe = screen.safe.expand(0.01);
    circle.center.x - circle.radius >= safe.left()
        && circle.center.x + circle.radius <= safe.right()
        && circle.center.y - circle.radius >= safe.top()
        && circle.center.y + circle.radius <= safe.bottom()
}

#[test]
fn every_control_lies_inside_the_safe_area() {
    for screen in screens() {
        for (control, circle) in full_pad(&screen) {
            assert!(inside(&screen, circle), "{control:?} on {screen:?}");
        }
        for slot in [Slot::P, Slot::A, Slot::B, Slot::C, Slot::D, Slot::E] {
            assert!(inside(&screen, screen.slot(slot)), "{slot:?} on {screen:?}");
        }
        for (index, arrow) in screen.link_arrows().into_iter().enumerate() {
            assert!(inside(&screen, arrow), "Link arrow {index} on {screen:?}");
        }
        for index in 0..4 {
            assert!(
                inside(&screen, screen.top(index)),
                "top {index} on {screen:?}"
            );
        }
        assert!(inside(&screen, screen.top_left()), "Back on {screen:?}");
        let ring = Circle {
            center: screen.stick_origin(),
            radius: 0.0225 * screen.u(),
        };
        assert!(inside(&screen, ring), "stick on {screen:?}");
        assert!(screen.stick_zone().contains(screen.stick_origin()));
    }
}
