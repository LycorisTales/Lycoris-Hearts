//! Particle sprite quads: billboard construction, texture and UV selection, blend state and bucket
//! assignment. Sprite records are synthesized in memory.
use lycoris_formats::fisp::SpriteRecord;
use lycoris_render::blend::BlendMode;
use lycoris_render::bucket;
use lycoris_render::sprites::{
    self, LiveParticle, NodeBillboard, PARTICLE_BUCKET, SpriteBatch, SpriteState, prim,
};
use std::io;

/// P0 is the lower corner, P1 the upper; ST0/ST1 the matching UV pair. The
/// duration lives in P0's `w` lane.
fn record(scale: f32) -> SpriteRecord {
    SpriteRecord {
        p0: [-scale, -scale, 0.0, 60.0],
        p1: [scale, scale, 0.0, 0.0],
        st0: [0.0, 0.25, 0.0, 1.0],
        st1: [0.5, 0.75, 0.0, 1.0],
        rgba: [1.0, 0.5, 0.25, 1.0],
    }
}

fn close(actual: f32, expected: f32, what: &str) {
    assert!(
        (actual - expected).abs() < 1e-4,
        "{what}: {actual} != {expected}"
    );
}

// ---------------------------------------------------------------------------
// The quad
// ---------------------------------------------------------------------------

/// With `theta = 0` the quad is the record's corners scaled per axis and laid
/// out on the `right`/`up` basis, in the VU's strip order
/// `(x0,y0) (x1,y0) (x0,y1) (x1,y1)`.
#[test]
fn an_unrotated_quad_is_the_record_corners_on_the_billboard_basis() -> io::Result<()> {
    let quad = sprites::quad(
        [10.0, 20.0, 30.0],
        [0.0, 2.0, 3.0],
        [255.0, 255.0, 255.0, 255.0],
        &record(1.0),
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
    );
    assert_eq!(
        quad.corners,
        [
            [10.0 - 2.0, 20.0 - 3.0, 30.0],
            [10.0 + 2.0, 20.0 - 3.0, 30.0],
            [10.0 - 2.0, 20.0 + 3.0, 30.0],
            [10.0 + 2.0, 20.0 + 3.0, 30.0],
        ],
        "strip order, X scaled by Sx and Y by Sy"
    );
    assert_eq!(
        quad.uvs,
        [[0.0, 0.25], [0.5, 0.25], [0.0, 0.75], [0.5, 0.75]],
        "the UVs come from the same record as the corners"
    );
    Ok(())
}

/// `M = R(theta) . diag(Sx, Sy)` with `R = [[cos, sin], [-sin, cos]]` — the
/// minus is on the **lower left** (micromem `0x15F`..`0x164`). A quarter turn
/// therefore maps `+x` to `-y`, not to `+y`.
#[test]
fn the_rotation_puts_its_minus_sign_on_the_lower_left() -> io::Result<()> {
    let quarter = std::f32::consts::FRAC_PI_2;
    let quad = sprites::quad(
        [0.0, 0.0, 0.0],
        [quarter, 1.0, 1.0],
        [255.0; 4],
        &record(1.0),
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
    );
    // Corner 1 is (x1, y0) = (+1, -1). ox = cos*1 + sin*(-1) = -1;
    // oy = -sin*1 + cos*(-1) = -1.
    close(quad.corners[1][0], -1.0, "rotated x");
    close(quad.corners[1][1], -1.0, "rotated y");
    Ok(())
}

#[test]
fn a_negative_sprite_scale_mirrors_the_quad_rather_than_being_clamped() -> io::Result<()> {
    let mirrored = sprites::quad(
        [0.0, 0.0, 0.0],
        [0.0, -2.0, 1.0],
        [255.0; 4],
        &record(1.0),
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
    );
    let upright = sprites::quad(
        [0.0, 0.0, 0.0],
        [0.0, 2.0, 1.0],
        [255.0; 4],
        &record(1.0),
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
    );
    assert_eq!(mirrored.corners[0][0], -upright.corners[0][0]);
    assert_eq!(mirrored.corners[1][0], -upright.corners[1][0]);
    assert_ne!(mirrored.corners[0][0], 0.0, "not clamped away");
    Ok(())
}

#[test]
fn the_colour_is_the_record_modulating_the_element_and_clamped_at_255() -> io::Result<()> {
    let quad = sprites::quad(
        [0.0, 0.0, 0.0],
        [0.0, 1.0, 1.0],
        [300.0, 200.0, 200.0, 128.0],
        &record(1.0),
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
    );
    close(quad.colours[0][0], 255.0, "300 * 1.0 clamps");
    close(quad.colours[0][1], 100.0, "200 * 0.5");
    close(quad.colours[0][2], 50.0, "200 * 0.25");
    close(quad.colours[0][3], 128.0, "128 * 1.0");
    assert!(quad.colours.iter().all(|colour| *colour == quad.colours[0]));
    Ok(())
}

/// The axes come from the view basis, because VU1 perturbs clip-space `x`/`y`.
#[test]
fn the_billboard_axes_are_the_view_basis_columns() -> io::Result<()> {
    let view = [
        [0.0, 0.0, 1.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [5.0, 6.0, 7.0, 1.0],
    ];
    let (right, up) = sprites::billboard_axes(&view);
    assert_eq!(right, [0.0, 1.0, 0.0]);
    assert_eq!(up, [0.0, 0.0, 1.0]);
    Ok(())
}

// ---------------------------------------------------------------------------
// Blend, PRIM and bucket
// ---------------------------------------------------------------------------

#[test]
fn blend_selection_is_a_closed_table_and_prim_is_a_textured_strip() -> io::Result<()> {
    for (blend, alpha) in [
        (BlendMode::Opaque, 0x44u8),
        (BlendMode::Alpha, 0x44),
        (BlendMode::Add, 0x48),
        (BlendMode::Subtract, 0x42),
    ] {
        let state = SpriteState::new(blend);
        assert_eq!(state.alpha, alpha, "{}", blend.name());
        assert!(state.two_sided, "a mirrored strip has no winding");
        assert_eq!(state.zmsk, blend != BlendMode::Opaque);
        assert_eq!(state.prim & prim::TME, prim::TME, "always textured");
        assert_eq!(state.prim & 0x7, prim::TRISTRIP);
    }
    // Textured additive sprites use PRIM 0x054.
    assert_eq!(SpriteState::new(BlendMode::Alpha).prim, 0x54);
    Ok(())
}

#[test]
fn the_evidenced_particle_layers_map_to_their_buckets() -> io::Result<()> {
    assert_eq!(sprites::bucket(1)?, PARTICLE_BUCKET);
    assert!(
        bucket::is_sorted(PARTICLE_BUCKET),
        "particles are depth sorted"
    );

    assert_eq!(sprites::bucket(0)?, 1);
    assert_eq!(sprites::bucket(2)?, 2);
    assert_eq!(sprites::bucket(3)?, 3);
    assert!(sprites::bucket(9).is_err());
    Ok(())
}

// ---------------------------------------------------------------------------
// One engine's batch
// ---------------------------------------------------------------------------

#[test]
fn a_batch_carries_one_quad_per_live_particle_and_refuses_a_stray_record() -> io::Result<()> {
    let sequence = [record(1.0), record(2.0)];
    let particles = [
        LiveParticle {
            position: [0.0, 0.0, 0.0],
            rotation: [0.0, 1.0, 1.0],
            colour: [255.0; 4],
            record: 0,
        },
        LiveParticle {
            position: [100.0, 0.0, 0.0],
            rotation: [0.0, 1.0, 1.0],
            colour: [255.0; 4],
            record: 1,
        },
    ];
    let batch = SpriteBatch::from_engine(
        1,
        BlendMode::Add,
        &sequence,
        &particles,
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
    )?;
    assert_eq!(batch.bucket, PARTICLE_BUCKET);
    assert_eq!(batch.state.alpha, 0x48);
    assert_eq!(batch.quads.len(), 2);
    // Record 1 is twice the size, so its half-width is 2, not 1.
    close(batch.quads[0].corners[1][0], 1.0, "record 0 half width");
    close(batch.quads[1].corners[1][0], 102.0, "record 1 half width");

    let stray = [LiveParticle {
        record: 7,
        ..particles[0]
    }];
    assert!(
        SpriteBatch::from_engine(
            1,
            BlendMode::Add,
            &sequence,
            &stray,
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
        )
        .is_err(),
        "an out-of-range record index is an error, not a clamp"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// The three reproduced billboard defects
// ---------------------------------------------------------------------------

#[test]
fn to_euler_takes_its_sign_from_m20_not_m02() -> io::Result<()> {
    let matrix = [
        [0.0, 0.0, 0.5, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [-0.5, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let engine = NodeBillboard::ENGINE.to_euler(&matrix);
    let corrected = NodeBillboard::CORRECTED.to_euler(&matrix);
    assert_eq!(
        engine[1], -corrected[1],
        "m[2][0] is negative where m[0][2] is positive, so the engine flips"
    );
    assert!(engine[1] < 0.0, "the engine's answer, defect included");
    Ok(())
}

#[test]
fn the_dead_normalize_leaves_the_unnormalised_basis_in_play() -> io::Result<()> {
    let unit = [
        [0.6, 0.8, 0.5, 0.0],
        [-0.8, 0.6, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let mut scaled = unit;
    for row in scaled.iter_mut().take(3) {
        for lane in row.iter_mut() {
            *lane *= 2.0;
        }
    }
    let a = NodeBillboard::ENGINE.to_euler(&unit);
    let b = NodeBillboard::ENGINE.to_euler(&scaled);
    assert_eq!(a[2], b[2], "atan2 is scale invariant");
    assert_ne!(
        a[1], b[1],
        "the pitch is not, because the discarded normalisation never applies"
    );
    const { assert!(NodeBillboard::ENGINE.dead_normalize) };
    Ok(())
}

#[test]
fn make_matrix_ignores_the_billboard_flags_so_a_parent_rotates_it_again() -> io::Result<()> {
    assert!(NodeBillboard::ENGINE.parent_rotates_billboard());
    assert!(!NodeBillboard::CORRECTED.parent_rotates_billboard());
    Ok(())
}

#[test]
fn the_flag_application_negates_x_and_z_and_always_adds_pi_to_y() -> io::Result<()> {
    let camera = [0.25, 0.5, 0.75];
    let all = NodeBillboard::ENGINE.apply(camera, [true, true, true]);
    close(all[0], -0.25, "X negated");
    close(all[1], 0.5 + sprites::PI, "Y not negated, plus pi");
    close(all[2], -0.75, "Z negated");

    let none = NodeBillboard::ENGINE.apply(camera, [false, false, false]);
    close(none[0], 0.0, "no X flag, no X");
    close(none[1], sprites::PI, "the pi is unconditional");
    close(none[2], 0.0, "no Z flag, no Z");
    Ok(())
}

/// One PAF primitive built by hand, so a test states its own fields.
fn primitive() -> lycoris_formats::paf::Primitive {
    lycoris_formats::paf::Primitive {
        masked_word: lycoris_formats::paf::ATTRIBUTE_WIDE_SCALE,
        masked_word_written: true,
        attribute_mask: lycoris_formats::paf::ATTRIBUTE_WIDE_SCALE,
        position: Some([300, 212]),
        source_uv: Some([472, 128]),
        origin: Some([12, 12]),
        size: Some([24, 24]),
        scale: Some([1.0, 1.0]),
        colours: Some([0x8080_8080; 4]),
        texture_page: Some(0x0001_2CFF),
        ..Default::default()
    }
}

#[test]
fn the_uv_window_is_the_source_uv_and_the_size_in_whole_texels() -> io::Result<()> {
    let fixed = sprites::sprite_uv_fixed([472, 128], [24, 24]);
    assert_eq!(fixed, [[472 << 4, 128 << 4], [496 << 4, 152 << 4]]);

    assert_eq!(fixed[0][0] >> 4, 472);
    assert_eq!((fixed[1][0] >> 4) - (fixed[0][0] >> 4), 24);
    assert_eq!(
        sprites::sprite_uv_texels([472, 128], [24, 24]),
        [[472, 128], [496, 152]]
    );
    // Against the 512x256 system page those are exact binary fractions.
    let uv = sprites::page_uv([472, 128], [24, 24], [512, 256])?;
    assert_eq!(
        uv,
        [472.0 / 512.0, 128.0 / 256.0, 496.0 / 512.0, 152.0 / 256.0]
    );
    // Keep out-of-page UVs for the native clamp sampler; do not crop the quad.
    assert_eq!(
        sprites::page_uv([0, 0], [512, 256], [512, 128])?,
        [0.0, 0.0, 1.0, 2.0]
    );
    assert!(sprites::page_uv([0, 0], [8, 8], [0, 8]).is_err());
    // A one-texel window is still a window; a zero-size one is degenerate.
    assert!(sprites::page_uv([511, 255], [1, 1], [512, 256]).is_ok());
    Ok(())
}

#[test]
fn the_plane_rect_is_position_minus_origin_with_the_scale_on_the_extent() {
    let placed = sprites::plane_sprite([300, 212], [12, 12], [24, 24], [1.0, 1.0]);
    assert_eq!(placed.mirrored, [false, false]);
    assert_eq!(
        placed.rect,
        lycoris_render::overlay::PlaneRect {
            x: 288,
            y: 200,
            width: 24,
            height: 24
        }
    );

    assert_eq!(sprites::scaled_extent(24, 1.0), 24);
    assert_eq!(sprites::scaled_extent(24, -1.0), 24, "the magnitude only");
    assert_eq!(sprites::scaled_extent(24, 2.0), 48);
    assert_eq!(
        sprites::scaled_extent(25, 0.5),
        12,
        "truncation, not rounding"
    );
    let doubled = sprites::plane_sprite([300, 212], [12, 12], [24, 24], [2.0, 2.0]);
    assert_eq!(
        doubled.rect,
        lycoris_render::overlay::PlaneRect {
            x: 276,
            y: 188,
            width: 48,
            height: 48
        }
    );
    // A negative scale swaps the pair, which is a mirror.
    let mirrored = sprites::plane_sprite([300, 212], [12, 12], [24, 24], [-1.0, 1.0]);
    assert_eq!(mirrored.mirrored, [true, false]);
    assert_eq!(mirrored.rect.width, 24);
}

#[test]
fn the_sprite_alpha_register_is_clear_s_own_unless_slot_11_rewrote_it() -> io::Result<()> {
    let default = sprites::sprite_alpha(None);
    assert_eq!(default.selectors(), (0, 1, 0, 1));
    assert_eq!(default.raw & 0xff, 0x44);
    assert_eq!(
        sprites::sprite_alpha_fix(None),
        0x80,
        "FIX 128 is the console's 1.0; it lives above GsAlpha's 32-bit raw"
    );
    assert_eq!(BlendMode::classify_checked(default)?, BlendMode::Alpha);
    assert_eq!(default, lycoris_render::overlay::fade_alpha());

    let additive = sprites::sprite_alpha(Some([0x48, 0x40]));
    assert_eq!(additive.selectors(), (0, 2, 0, 1));
    assert_eq!(BlendMode::classify_checked(additive)?, BlendMode::Add);
    assert_eq!(sprites::sprite_alpha_fix(Some([0x48, 0x40])), 0x40);
    Ok(())
}

/// One evaluated primitive to one overlay item, with the caller's seed
/// deciding whether it is drawn at all.
#[test]
fn a_paf_primitive_becomes_one_overlay_quad() -> io::Result<()> {
    use lycoris_formats::paf;
    use lycoris_render::overlay::{OverlayKind, TextureKey, TextureRef};
    let key = TextureKey {
        id: 0x0200,
        revision: 1,
    };
    let uv = sprites::page_uv([472, 128], [24, 24], [512, 256])?;
    let reference = TextureRef { key, uv };
    let item = sprites::paf_item(
        &primitive(),
        paf::CURSOR_SEED_ATTRIBUTE,
        Some(reference),
        50,
        7,
    )?
    .ok_or_else(|| io::Error::other("the cursor primitive produced no item"))?;
    assert_eq!(item.priority, 50);
    assert_eq!(item.sequence, 7);
    assert_eq!(item.rect, [288.0, 200.0, 24.0, 24.0]);
    assert_eq!(item.corners, [0x8080_8080; 4]);
    assert!(item.flat(), "one colour to all four corners");
    assert_eq!(item.texture.map(|t| t.uv), Some(uv));
    assert_eq!(item.blend, BlendMode::Alpha);
    assert_eq!(
        item.scale,
        lycoris_render::overlay::ColourScale::Modulate128
    );

    assert!(
        sprites::paf_item(&primitive(), paf::SEED_ATTRIBUTE, Some(reference), 50, 7)?.is_none()
    );
    let untextured = sprites::paf_item(&primitive(), paf::ATTRIBUTE_BLEND, Some(reference), 50, 7)?
        .ok_or_else(|| io::Error::other("no item"))?;
    assert_eq!(untextured.texture, None);
    assert_eq!(
        untextured.scale,
        lycoris_render::overlay::ColourScale::Direct255
    );
    // No position or no size is no quad, never a zero-extent one.
    let mut bare = primitive();
    bare.size = None;
    assert!(
        sprites::paf_item(&bare, paf::CURSOR_SEED_ATTRIBUTE, Some(reference), 50, 7)?.is_none()
    );
    // The filtered path mirrors the geometry, keeping UVs and colours
    // attached to their authored corners.
    let mut flipped = primitive();
    flipped.scale = Some([-1.0, 1.0]);
    flipped.colours = Some([1, 2, 3, 4]);
    let mirrored = sprites::paf_item(&flipped, paf::CURSOR_SEED_ATTRIBUTE, Some(reference), 50, 7)?
        .ok_or_else(|| io::Error::other("mirrored primitive produced no item"))?;
    assert_eq!(mirrored.rect, [288.0, 200.0, 24.0, 24.0]);
    let OverlayKind::ScriptSprite { points, filter, .. } = mirrored.kind else {
        return Err(io::Error::other("filtered mirror lost its corner geometry"));
    };
    assert_eq!(filter, 1);
    assert_eq!(
        points.map(|point| point.map(f64::from_bits)),
        [
            [312.0, 200.0],
            [288.0, 200.0],
            [312.0, 224.0],
            [288.0, 224.0]
        ]
    );
    assert_eq!(mirrored.texture.unwrap().uv, uv);
    assert_eq!(mirrored.corners, [1, 2, 3, 4]);

    // Point sampling uses an upright rectangle with swapped UVs/colours,
    // which must produce the same corner correspondence.
    flipped.bit_pair = Some([0, 0]);
    let mirrored = sprites::paf_item(&flipped, paf::CURSOR_SEED_ATTRIBUTE, Some(reference), 50, 7)?
        .ok_or_else(|| io::Error::other("point-sampled mirror produced no item"))?;
    assert_eq!(mirrored.rect, [288.0, 200.0, 24.0, 24.0]);
    assert_eq!(mirrored.texture.unwrap().uv, [uv[2], uv[1], uv[0], uv[3]]);
    assert_eq!(mirrored.corners, [2, 1, 4, 3]);
    Ok(())
}

/// Archive-5 camp back member 18 has ±π/2 slot-9 panels. The GS rotation
/// leaves the UV order attached to the four authored corners while rotating
/// their positions around the sprite position, including its origin.
#[test]
fn a_paf_slot9_quarter_turn_retains_corner_uv_correspondence() -> io::Result<()> {
    use lycoris_formats::paf;
    use lycoris_render::overlay::{OverlayKind, TextureKey, TextureRef};
    let mut source = primitive();
    source.angle = Some(std::f32::consts::FRAC_PI_2);
    source.colours = Some([1, 2, 3, 4]);
    let uv = sprites::page_uv([472, 128], [24, 24], [512, 256])?;
    let texture = TextureRef {
        key: TextureKey {
            id: 0x0200,
            revision: 1,
        },
        uv,
    };
    let item = sprites::paf_item(&source, paf::CURSOR_SEED_ATTRIBUTE, Some(texture), 50, 7)?
        .ok_or_else(|| io::Error::other("rotated PAF hidden"))?;
    let OverlayKind::ScriptSprite { points, .. } = item.kind else {
        return Err(io::Error::other("slot-9 rotation lost its four corners"));
    };
    let actual = points.map(|point| point.map(|bits| f64::from_bits(bits) as i32));
    assert_eq!(actual, [[288, 224], [288, 200], [312, 224], [312, 200]]);
    assert_eq!(
        item.texture.unwrap().uv,
        uv,
        "UVs remain attached to authored corners"
    );
    assert_eq!(item.corners, [1, 2, 3, 4]);
    let mut mirror = source;
    mirror.scale = Some([-1.0, 1.0]);
    let mirrored = sprites::paf_item(&mirror, paf::CURSOR_SEED_ATTRIBUTE, Some(texture), 50, 8)?
        .ok_or_else(|| io::Error::other("mirrored rotation hidden"))?;
    let OverlayKind::ScriptSprite {
        points: mirrored_points,
        ..
    } = mirrored.kind
    else {
        return Err(io::Error::other(
            "mirrored slot-9 rotation lost its four corners",
        ));
    };
    let mirrored_xy = mirrored_points.map(|point| point.map(|bits| f64::from_bits(bits) as i32));
    assert_eq!(
        mirrored_xy,
        [[288, 200], [288, 224], [312, 200], [312, 224]]
    );
    assert_eq!(
        mirrored.texture.unwrap().uv,
        uv,
        "negative X follows corner geometry, not double-mirrored UVs"
    );
    assert_eq!(mirrored.corners, [1, 2, 3, 4]);
    Ok(())
}
