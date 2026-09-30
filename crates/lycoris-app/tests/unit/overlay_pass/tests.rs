use super::*;
use lycoris_render::overlay::{self, Aspect, OverlayKind, PlaneRect, TextureRef};

fn item(priority: u16, sequence: u32) -> OverlayItem {
    overlay::plane_quad(
        PlaneRect {
            x: 0,
            y: 0,
            width: 10,
            height: 10,
        },
        [0x8080_8080; 4],
        None,
        priority,
        sequence,
    )
}

#[test]
fn the_order_check_accepts_the_engine_order_and_names_a_violation() {
    assert!(verify_order(&[item(55, 0), item(50, 1), item(10, 2)]).is_ok());
    assert!(verify_order(&[item(50, 0), item(50, 1)]).is_ok());
    let error = match verify_order(&[item(10, 0), item(50, 1)]) {
        Ok(()) => panic!("an out-of-order list was accepted"),
        Err(error) => error.to_string(),
    };
    assert!(error.contains("overlay_order_violation"), "{error}");
    // Equal priority with a descending sequence is also a violation.
    assert!(verify_order(&[item(50, 3), item(50, 1)]).is_err());
}

#[test]
fn a_placement_is_derived_from_the_capture_target_it_will_draw_into() {
    let placement = match capture_placement(CaptureTarget::default(), Aspect::WIDE) {
        Ok(placement) => placement,
        Err(error) => panic!("{error}"),
    };
    assert_eq!(placement.canvas, [1280, 720]);
    assert_eq!(placement.frame.width, 1280);
    assert_eq!(placement.plane.width, 960);
}

#[test]
fn the_flag_word_follows_the_item_not_the_pipeline() {
    let untextured = item(50, 0);
    assert!(!untextured.textured());
    assert_eq!(untextured.blend, BlendMode::Alpha);
    let textured = overlay::glyph_quad(
        PlaneRect {
            x: 0,
            y: 0,
            width: 22,
            height: 44,
        },
        0x8080_8080,
        TextureRef {
            key: TextureKey { id: 4, revision: 2 },
            uv: [0.0, 0.0, 1.0, 1.0],
        },
        1,
    );
    assert!(textured.textured());
    assert_eq!(textured.kind, OverlayKind::Glyph);
    // The three flags this pass sets, restated from the item's own fields.
    assert_eq!(FLAG_TEXTURED | FLAG_PREMULTIPLY | FLAG_SDF, 7);
}

/// A UV window names exactly one cell, and the field flags are read by it.
#[test]
fn a_uv_window_names_the_cell_whose_flag_the_pass_reads() {
    let atlas = lycoris_render::overlay::SdfAtlas {
        palette: lycoris_render::font_glyphs::BankPalette::DIALOGUE,
        columns: 16,
        rows: 3,
        field: (0..48).map(|index| index % 3 == 0).collect(),
    };
    for index in 0..48u32 {
        let uv = match overlay::atlas_uv(index, 16, 3) {
            Ok(uv) => uv,
            Err(error) => panic!("{error}"),
        };
        assert_eq!(
            atlas.cell_is_field(uv),
            index % 3 == 0,
            "cell {index} at {uv:?}"
        );
    }
    // A window outside the atlas names no cell rather than a wrong one.
    assert!(!atlas.cell_is_field([2.0, 2.0, 3.0, 3.0]));
    assert!(!atlas.cell_is_field([-1.0, 0.0, 0.0, 1.0]));
}

/// **The measurement.** The ring's width on screen, and the same `a` drawn
/// at eight sub-pixel phases and two canvas sizes.
///
/// It runs the whole pass on a real device and reads the picture back, so
/// what it measures is the drawn ring and not the atlas. Skipped, loudly,
/// where no adapter or no copy of the typeface is present — the font is
/// never distributed with this workspace.
#[test]
fn the_field_draws_the_measured_ring_and_does_not_change_with_sub_pixel_phase() {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
        eprintln!("skipped: no GPU adapter");
        return;
    };
    let Ok((device, queue)) = pollster::block_on(adapter.request_device(&Default::default()))
    else {
        eprintln!("skipped: no device");
        return;
    };
    let cases = match check_sdf_glyph(&device, &queue) {
        Ok(Some(cases)) => cases,
        Ok(None) => {
            eprintln!("skipped: no cut of the family is installed");
            return;
        }
        Err(error) => panic!("{error}"),
    };
    for case in &cases {
        println!(
            "{}: {:.4} px per plane unit, ring {:.3} across / {:.3} down plane units, \
             ink {:.4} per square plane unit",
            case.name, case.pixels_per_plane, case.ring_across, case.ring_down, case.ink_density
        );
    }
    // 1. The ring. OUTLINE_RING is 2.125 cell units, and a cell unit is
    //    22/32 of a plane unit across and 44/32 down.
    let across = f64::from(lycoris_render::font_glyphs::OUTLINE_RING) * 22.0 / 32.0;
    let down = f64::from(lycoris_render::font_glyphs::OUTLINE_RING) * 44.0 / 32.0;
    let mut rings = 0;
    for case in cases
        .iter()
        .filter(|case| case.glyph == 'H' && case.name.starts_with("SignedDistance"))
    {
        rings += 1;
        let tolerance = 1.0 / case.pixels_per_plane;
        assert!(
            (case.ring_across - across).abs() < tolerance,
            "{}: the ring is {across:.3} plane units across, measured {:.3}",
            case.name,
            case.ring_across
        );
        assert!(
            (case.ring_down - down).abs() < tolerance,
            "{}: the ring is {down:.3} plane units down, measured {:.3}",
            case.name,
            case.ring_down
        );
    }
    assert!(rings >= 2, "only {rings} ring measurements were taken");
    // 2. The sub-pixel phase. The same `a`, drawn at eight plane positions,
    //    must carry the same ink whatever fraction of a pixel it lands on.
    let spread = |wanted: &str| -> (f64, f64) {
        let inks: Vec<f64> = cases
            .iter()
            .filter(|case| case.name.starts_with(wanted) && case.glyph == 'a')
            .map(|case| case.ink_density)
            .collect();
        let count = inks.len().max(1) as f64;
        let mean = inks.iter().sum::<f64>() / count;
        let worst = inks
            .iter()
            .map(|ink| (ink - mean).abs())
            .fold(0.0f64, f64::max);
        (mean, if mean > 0.0 { worst / mean } else { 0.0 })
    };
    let (field_mean, field_spread) = spread("SignedDistance");
    let (colour_mean, colour_spread) = spread("Colour");
    println!(
        "ink density: field {field_mean:.4} +/-{:.3}%, colour {colour_mean:.4} +/-{:.3}%",
        field_spread * 100.0,
        colour_spread * 100.0
    );
    assert!(field_mean > 0.0 && colour_mean > 0.0, "nothing was drawn");
    assert!(
        field_spread < 0.01,
        "the field path's ink moves by {:.3}% with the sub-pixel phase",
        field_spread * 100.0
    );
    assert!(
        field_spread < colour_spread,
        "the field path ({:.3}%) is not steadier than the point-sampled colour raster \
         ({:.3}%)",
        field_spread * 100.0,
        colour_spread * 100.0
    );
}
