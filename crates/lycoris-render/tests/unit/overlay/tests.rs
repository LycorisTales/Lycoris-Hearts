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
fn the_fade_quad_covers_the_whole_plane_box_exactly() {
    let placement = narrow_720p();
    // 4:3 in a 1280x720 canvas: the frame is 960 wide, centred.
    assert_eq!(
        placement.frame,
        PixelBox {
            x: 160,
            y: 0,
            width: 960,
            height: 720
        }
    );
    // The plane box is 4:3 too, so it is the frame box.
    assert_eq!(placement.plane, placement.frame);
    let rect = fade_quad([0x8000_0000; 4], 0).pixels(&placement);
    assert!((rect.x0 - 160.0).abs() < 1e-9, "{rect:?}");
    assert!((rect.x1 - 1120.0).abs() < 1e-9, "{rect:?}");
    assert!((rect.y0 - 0.0).abs() < 1e-9, "{rect:?}");
    assert!((rect.y1 - 720.0).abs() < 1e-9, "{rect:?}");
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
fn the_presentation_bars_are_the_exact_pixels_outside_the_frame() {
    let placement = narrow_720p();
    let bars = presentation_bars(&placement, 0x8000_0000, 0);
    assert_eq!(bars.len(), 2);
    let left = bars[0].pixels(&placement);
    let right = bars[1].pixels(&placement);
    assert_eq!(
        (left.x0, left.x1, left.y0, left.y1),
        (0.0, 160.0, 0.0, 720.0)
    );
    assert_eq!(
        (right.x0, right.x1, right.y0, right.y1),
        (1120.0, 1280.0, 0.0, 720.0)
    );
    assert_eq!(bars[0].sequence + 1, bars[1].sequence);
    assert!(bars.iter().all(|bar| bar.note.is_some()));
}

#[test]
fn a_tall_canvas_letterboxes_top_and_bottom() {
    let placement = match Placement::new([1280, 1024], Aspect::WIDE) {
        Ok(placement) => placement,
        Err(error) => panic!("{error}"),
    };
    assert_eq!(placement.frame.width, 1280);
    assert_eq!(placement.frame.height, 720);
    assert_eq!(placement.frame.y, 152);
    let bars = placement.bars();
    assert_eq!(bars.len(), 2);
    assert_eq!((bars[0].y0, bars[0].y1), (0.0, 152.0));
    assert_eq!((bars[1].y0, bars[1].y1), (872.0, 1024.0));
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
fn the_fade_register_is_the_alpha_equation_the_blend_module_names() {
    let alpha = fade_alpha();
    assert_eq!(alpha.selectors(), (0, 1, 0, 1));
    assert_eq!(BlendMode::classify(alpha), BlendMode::Alpha);
    assert!(BlendMode::classify_checked(alpha).is_ok());
    // TME and AA1 are both clear in PRIM 0x24C.
    assert_eq!(FADE_PRIM & (1 << 4), 0);
    assert_eq!(FADE_PRIM & (1 << 7), 0);
    // ABE and IIP are set, and the type is a triangle strip.
    assert_ne!(FADE_PRIM & (1 << 6), 0);
    assert_ne!(FADE_PRIM & (1 << 3), 0);
    assert_eq!(FADE_PRIM & 7, 4);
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
fn modulate_is_the_128_scale_and_saturates() {
    assert_eq!(modulate(255, 128), 255);
    assert_eq!(modulate(128, 128), 128);
    assert_eq!(modulate(200, 200), 255);
    assert_eq!(modulate(64, 128), 64);
    // An untextured item is on the plain 0..255 scale.
    assert_eq!(
        source_bytes(
            corner_word([10, 128, 255, 128]),
            None,
            ColourScale::Direct255
        ),
        [10, 128, 255, 128]
    );
    assert_eq!(
        source_bytes(
            corner_word([128, 64, 128, 128]),
            Some([64, 128, 255, 128]),
            ColourScale::Modulate128
        ),
        [64, 64, 255, 128]
    );
}

#[test]
fn corner_words_round_trip_in_the_registers_own_packing() {
    let word = 0x8040_2010;
    assert_eq!(corner_channels(word), [0x10, 0x20, 0x40, 0x80]);
    assert_eq!(corner_word(corner_channels(word)), word);
    assert_eq!(CORNER_ORDER.len(), 4);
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
fn a_gouraud_item_is_refused_by_the_cpu_oracle_rather_than_approximated() {
    let placement = narrow_720p();
    let item = fade_quad([0x8000_0000, 0x4000_0000, 0x8000_0000, 0x8000_0000], 0);
    assert!(!item.flat());
    assert!(item.note.is_some());
    assert!(composite_pixel(&[item], &placement, [640, 360], [0, 0, 0], |_, _| None).is_err());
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

/// A gouraud item whose corners do **not** lie on one plane is still
/// refused: there the strip's own triangle split decides the colour.
#[test]
fn a_non_planar_gouraud_item_is_still_refused() {
    let placement = narrow_720p();
    let corners = [0x8000_0000, 0x4000_0000, 0x8000_0000, 0x8000_0000];
    assert!(!corners_planar(corners));
    let item = fade_quad(corners, 0);
    assert!(!item.oracle_ready());
    assert!(composite_pixel(&[item], &placement, [640, 360], [0, 0, 0], |_, _| None).is_err());
    // And a planar one is accepted by the same gate.
    let planar = fade_quad([0x7800_0000, 0x1800_0000, 0x7800_0000, 0x1800_0000], 0);
    assert!(planar.planar_gouraud());
    assert!(planar.oracle_ready());
    assert!(composite_pixel(&[planar], &placement, [640, 360], [0, 0, 0], |_, _| None).is_ok());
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

#[test]
fn an_overlay_image_refuses_host_expanded_alpha_and_a_short_buffer() {
    let key = TextureKey { id: 1, revision: 0 };
    let good = RgbaImage {
        dimensions: [2, 2],
        pixels: vec![[1, 2, 3, 4]; 4],
        alpha: AlphaScale::GsStored,
    };
    assert!(OverlayImage::new(key, &good).is_ok());
    let expanded = RgbaImage {
        dimensions: [2, 2],
        pixels: vec![[1, 2, 3, 4]; 4],
        alpha: AlphaScale::Host8Bit,
    };
    assert!(OverlayImage::new(key, &expanded).is_err());
    let short = RgbaImage {
        dimensions: [2, 2],
        pixels: vec![[1, 2, 3, 4]; 3],
        alpha: AlphaScale::GsStored,
    };
    assert!(OverlayImage::new(key, &short).is_err());
}

#[test]
fn a_degenerate_canvas_or_aspect_is_refused() {
    assert!(Placement::new([0, 720], Aspect::WIDE).is_err());
    assert!(Placement::new([1280, 0], Aspect::WIDE).is_err());
    assert!(
        Placement::new(
            [1280, 720],
            Aspect {
                numerator: 0,
                denominator: 1
            }
        )
        .is_err()
    );
}

#[test]
fn a_pixel_span_clips_to_the_raster_and_reports_a_miss() {
    let rect = PixelRect {
        x0: -5.0,
        y0: 2.25,
        x1: 3.5,
        y1: 9.0,
    };
    assert_eq!(rect.span(8, 8), Some([2, 8, 0, 4]));
    let missed = PixelRect {
        x0: 20.0,
        y0: 0.0,
        x1: 30.0,
        y1: 8.0,
    };
    assert_eq!(missed.span(8, 8), None);
    let degenerate = PixelRect {
        x0: 1.0,
        y0: 1.0,
        x1: 1.0,
        y1: 4.0,
    };
    assert!(degenerate.is_empty());
    assert_eq!(degenerate.span(8, 8), None);
}
