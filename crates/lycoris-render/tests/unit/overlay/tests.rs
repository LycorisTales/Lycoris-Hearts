use super::*;

fn narrow_720p() -> Placement {
    match Placement::new([1280, 720], Aspect::NARROW) {
        Ok(placement) => placement,
        Err(_) => Placement {
            canvas: [0, 0],
            frame: PixelBox {
                x: 0,
                y: 0,
                width: 0,
                height: 0,
            },
            plane: PixelBox {
                x: 0,
                y: 0,
                width: 0,
                height: 0,
            },
        },
    }
}

#[test]
fn the_priority_table_is_the_engine_order_and_lower_lands_on_top() {
    let mut items = vec![
        fade_quad([0x8000_0000; 4], 0),
        glyph_quad(
            PlaneRect {
                x: 0,
                y: 0,
                width: 22,
                height: 44,
            },
            0x8080_8080,
            TextureRef {
                key: TextureKey { id: 1, revision: 0 },
                uv: [0.0, 0.0, 1.0, 1.0],
            },
            1,
        ),
        message_box(
            PlaneRect {
                x: -200,
                y: 120,
                width: 400,
                height: 100,
            },
            [0x4020_2020; 4],
            None,
            2,
        ),
    ];
    submission_order(&mut items);
    let order: Vec<_> = items.iter().map(|item| item.kind).collect();
    // Balloon 55, then text 50, then the fade at 10 last, so the fade lands
    // on top of both — the ordering `cutscene_render` relies on.
    assert_eq!(
        order,
        vec![
            OverlayKind::MessageBox,
            OverlayKind::Glyph,
            OverlayKind::FadeQuad
        ]
    );
}

#[test]
fn equal_priorities_break_by_sequence_not_by_kind() {
    let cursor = plane_quad(
        PlaneRect {
            x: 288,
            y: 208,
            width: 24,
            height: 24,
        },
        [0x8080_8080; 4],
        None,
        priority::TALK_CURSOR,
        7,
    );
    let glyph = glyph_quad(
        PlaneRect {
            x: 0,
            y: 0,
            width: 22,
            height: 44,
        },
        0x8080_8080,
        TextureRef {
            key: TextureKey { id: 3, revision: 1 },
            uv: [0.0, 0.0, 1.0, 1.0],
        },
        2,
    );
    assert_eq!(cursor.priority, glyph.priority);
    let mut items = vec![cursor.clone(), glyph.clone()];
    submission_order(&mut items);
    assert_eq!(items[0].sequence, 2);
    let mut reversed = vec![glyph, cursor];
    submission_order(&mut reversed);
    assert_eq!(reversed[0].sequence, 2);
}

#[test]
fn a_16_9_canvas_at_16_9_leaves_no_bars_and_a_4_3_plane_inside_it() {
    let placement = match Placement::new([1280, 720], Aspect::WIDE) {
        Ok(placement) => placement,
        Err(error) => panic!("{error}"),
    };
    assert_eq!(
        placement.frame,
        PixelBox {
            x: 0,
            y: 0,
            width: 1280,
            height: 720
        }
    );
    assert_eq!(
        placement.plane,
        PixelBox {
            x: 160,
            y: 0,
            width: 960,
            height: 720
        }
    );
    assert!(placement.bars().is_empty());
    assert!(presentation_bars(&placement, 0x8000_0000, 0).is_empty());
}

#[test]
fn the_advance_indicator_lands_where_the_savestate_says() {
    // A 24x24 sprite at (300, 220) with origin (12, 12) occupies x 608..632 and y 448..472 in
    // 640x480 output.
    let placement = match Placement::new([640, 480], Aspect::NARROW) {
        Ok(placement) => placement,
        Err(error) => panic!("{error}"),
    };
    assert_eq!(placement.plane.width, 640);
    let rect = plane_quad(
        PlaneRect {
            x: 300 - 12,
            y: 220 - 12,
            width: 24,
            height: 24,
        },
        [0x8080_8080; 4],
        None,
        priority::TALK_CURSOR,
        0,
    )
    .pixels(&placement);
    assert_eq!(
        [
            rect.x0.round(),
            rect.y0.round(),
            rect.x1.round(),
            rect.y1.round()
        ],
        [608.0, 448.0, 632.0, 472.0]
    );
}

#[test]
fn the_integer_blend_is_the_gs_rule_and_not_a_float_lerp() {
    // Half alpha over black: (255 - 0) * 64 >> 7 = 127, not 128.
    assert_eq!(
        composite([255, 255, 255, 64], [0, 0, 0], BlendMode::Alpha),
        [127; 3]
    );
    // A one-LSB source truncates away where a float would round up.
    assert_eq!(
        composite([255, 255, 255, 1], [0, 0, 0], BlendMode::Alpha),
        [1; 3]
    );
    // Over-bright As above 128 subtracts the destination.
    assert_eq!(
        composite([100, 100, 100, 255], [200, 200, 200], BlendMode::Alpha),
        [0; 3]
    );
    assert_eq!(
        composite([100, 50, 25, 128], [200, 220, 240], BlendMode::Subtract),
        [100, 170, 215]
    );
    assert_eq!(
        composite([10, 128, 255, 128], [0, 0, 0], BlendMode::Opaque),
        [10, 128, 255]
    );
}

#[test]
fn compositing_a_pixel_walks_the_ordered_list() {
    let placement = narrow_720p();
    let mut items = vec![
        fade_quad([corner_word([255, 0, 0, 64]); 4], 0),
        message_box(
            PlaneRect {
                x: -320,
                y: -240,
                width: 640,
                height: 480,
            },
            [corner_word([0, 0, 255, 128]); 4],
            None,
            1,
        ),
    ];
    submission_order(&mut items);
    let inside = match composite_pixel(&items, &placement, [640, 360], [0, 0, 0], |_, _| None) {
        Ok(value) => value,
        Err(error) => panic!("{error}"),
    };
    // Box first (opaque blue), then the fade at 64/128 toward red.
    let after_box = composite([0, 0, 255, 128], [0, 0, 0], BlendMode::Alpha);
    assert_eq!(after_box, [0, 0, 255]);
    assert_eq!(
        inside,
        composite([255, 0, 0, 64], after_box, BlendMode::Alpha)
    );
    // Outside the plane box nothing is touched.
    let outside = match composite_pixel(&items, &placement, [10, 360], [7, 8, 9], |_, _| None) {
        Ok(value) => value,
        Err(error) => panic!("{error}"),
    };
    assert_eq!(outside, [7, 8, 9]);
}

#[test]
fn a_planar_gouraud_item_is_answered_and_its_ramp_is_the_plane() {
    let corners = [0x7880_8080, 0x1880_8080, 0x7880_8080, 0x1880_8080];
    assert!(corners_planar(corners));
    // A quad 100 pixels wide: the ramp runs 0x78 at the left edge to 0x18
    // at the right, evaluated at the pixel centre.
    let rect = PixelRect {
        x0: 0.0,
        y0: 0.0,
        x1: 100.0,
        y1: 10.0,
    };
    for (x, y) in [(0u32, 0u32), (0, 9), (99, 0), (50, 5)] {
        let word = interpolated_corner(corners, &rect, [x, y]);
        let channels = corner_channels(word);
        assert_eq!(
            [channels[0], channels[1], channels[2]],
            [0x80, 0x80, 0x80],
            "rgb is constant across the plate"
        );
        // Alpha depends on x only, never on y.
        let expected = (120.0 + (24.0 - 120.0) * (f64::from(x) + 0.5) / 100.0).trunc() as u8;
        assert_eq!(channels[3], expected, "alpha at ({x}, {y})");
    }
    assert_eq!(
        corner_channels(interpolated_corner(corners, &rect, [0, 0]))[3],
        119
    );
    assert_eq!(
        corner_channels(interpolated_corner(corners, &rect, [99, 0]))[3],
        24
    );
}

#[test]
fn atlas_uvs_land_on_texel_edges_and_refuse_an_absent_cell() {
    assert_eq!(
        match atlas_uv(0, 4, 2) {
            Ok(uv) => uv,
            Err(error) => panic!("{error}"),
        },
        [0.0, 0.0, 0.25, 0.5]
    );
    assert_eq!(
        match atlas_uv(5, 4, 2) {
            Ok(uv) => uv,
            Err(error) => panic!("{error}"),
        },
        [0.25, 0.5, 0.5, 1.0]
    );
    assert!(atlas_uv(8, 4, 2).is_err());
    assert!(atlas_uv(0, 0, 2).is_err());
}

/// Fit to window: the plane is the composed 16:9 frame inside a wider frame.
/// Fills reach the frame's edges, and with the plane filling the frame that
/// is an identity.
#[test]
fn an_inset_plane_extends_fills() {
    let full = PixelBox {
        x: 0,
        y: 0,
        width: 2560,
        height: 720,
    };
    let composed = PixelBox {
        x: 640,
        y: 0,
        width: 1280,
        height: 720,
    };
    let fit = Placement {
        canvas: [2560, 720],
        frame: full,
        plane: composed,
    };
    assert!(fit.plane_inset());
    let fade = fade_quad([0x8000_0000; 4], 0);
    assert_eq!(fade.reach, Reach::Fill);
    let rect = fade.pixels(&fit);
    assert_eq!(
        (rect.x0, rect.y0, rect.x1, rect.y1),
        (0.0, 0.0, 2560.0, 720.0)
    );
    // An item inside the plane is not moved.
    let inner = PixelRect {
        x0: 700.0,
        y0: 100.0,
        x1: 900.0,
        y1: 200.0,
    };
    let kept = fit.fill_rect(inner);
    assert_eq!((kept.x0, kept.x1), (700.0, 900.0));
    let sixteen_nine = Placement {
        canvas: [1280, 720],
        frame: composed_at_origin(),
        plane: composed_at_origin(),
    };
    assert!(!sixteen_nine.plane_inset());
    let same = fade.pixels(&sixteen_nine);
    assert_eq!((same.x0, same.x1), (0.0, 1280.0));
}

fn composed_at_origin() -> PixelBox {
    PixelBox {
        x: 0,
        y: 0,
        width: 1280,
        height: 720,
    }
}

/// The event obi in a Fit to window frame taller than the plane (a near-square
/// window around 4:3) is never stretched down: each band keeps its height and
/// moves to the frame's top or bottom, so the extra height shows picture, or
/// stays at the plane's edge when events are kept framed. Across it reaches
/// the frame's ends; in a frame no taller than the plane it stays.
#[test]
fn obi_bands_move_with_the_frame_edge_at_their_own_height() {
    let box_of = |x, y, width, height| PixelBox {
        x,
        y,
        width,
        height,
    };
    let tall = Placement {
        canvas: [1000, 1300],
        frame: box_of(0, 0, 1000, 1300),
        plane: box_of(0, 150, 1000, 1000),
    };
    let top = PixelRect {
        x0: 0.0,
        y0: 150.0,
        x1: 1000.0,
        y1: 200.0,
    };
    let bottom = PixelRect {
        x0: 0.0,
        y0: 1100.0,
        x1: 1000.0,
        y1: 1150.0,
    };
    let moved = |rect: PixelRect| {
        let r = tall.band_rect(rect, true);
        [r.x0, r.y0, r.x1, r.y1]
    };
    assert_eq!(moved(top), [0.0, 0.0, 1000.0, 50.0]);
    assert_eq!(moved(bottom), [0.0, 1250.0, 1000.0, 1300.0]);
    let framed = tall.band_rect(top, false);
    assert_eq!(
        [framed.x0, framed.y0, framed.x1, framed.y1],
        [0.0, 150.0, 1000.0, 200.0]
    );
    // A stretched Fill band would have covered the whole extra height.
    let filled = tall.fill_rect(top);
    assert_eq!([filled.y0, filled.y1], [0.0, 200.0]);
    let wide = Placement {
        canvas: [2000, 900],
        frame: box_of(0, 0, 2000, 900),
        plane: box_of(400, 0, 1200, 900),
    };
    let band = PixelRect {
        x0: 400.0,
        y0: 0.0,
        x1: 1600.0,
        y1: 60.0,
    };
    let r = wide.band_rect(band, true);
    assert_eq!([r.x0, r.y0, r.x1, r.y1], [0.0, 0.0, 2000.0, 60.0]);
}

/// A host menu page under Fit to window: the plane is the composed frame's
/// box centred in the larger target, and with equal sizes the placement is
/// the plain draw target's.
#[test]
fn a_centred_plane_sits_in_the_middle_of_its_frame() {
    let wide = match Placement::centred_plane([1720, 720], [1280, 720]) {
        Ok(placement) => placement,
        Err(error) => panic!("{error}"),
    };
    assert_eq!(wide.canvas, [1720, 720]);
    assert_eq!(
        (wide.frame.x, wide.frame.width, wide.frame.height),
        (0, 1720, 720)
    );
    assert_eq!(
        (
            wide.plane.x,
            wide.plane.y,
            wide.plane.width,
            wide.plane.height
        ),
        (220, 0, 1280, 720)
    );
    assert!(wide.plane_inset());
    let same = match (
        Placement::centred_plane([1280, 720], [1280, 720]),
        Placement::draw_target([1280, 720]),
    ) {
        (Ok(a), Ok(b)) => (a, b),
        _ => panic!("placement refused"),
    };
    assert_eq!(same.0, same.1);
    assert!(Placement::centred_plane([1280, 720], [0, 720]).is_err());
}
