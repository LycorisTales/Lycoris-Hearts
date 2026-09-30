//! An optional debug-HUD reference mask, checked against its measured frames.
//!
//! A mask is a claim about where something is in a picture. This test makes the
//! claim falsifiable: it finds the HUD glyph pixels in each locally supplied console
//! frame the same way the rectangles were measured — near-white, low-saturation
//! pixels, which is what the debug font draws and what the scene around it does
//! not — and asserts that every one of them inside a generous band around a
//! rectangle is inside that rectangle. A rectangle that had drifted, been
//! written for the wrong frame size, or lost its margin would fail here rather
//! than quietly measure HUD text as a render difference.
use lycoris_validation::{
    image::Rgba8,
    mask::{Mask, MaskRegion},
};
use std::{io, path::PathBuf};

/// Frames the six-line HUD is actually on. The two `Extra - … Debug Char
/// Viewer` states are the Motion Checker harness, whose screen is a different
/// debug overlay with no Core Speed block, MapNum or CD Status; the mask does
/// not describe them and this test does not claim it does.
const GAMEPLAY_FRAMES: [&str; 9] = [
    "1 - Map6",
    "2 - Nuevo NPC",
    "3 - Jacks Place",
    "4 - Map312",
    "5 - 500_13 Mid Scene",
    "6 - 500_13 Fade in",
    "7 - 16x9 Map312",
    "8 - Nuevo Night",
    "9 - Title Card Battle",
];

/// A glyph pixel: bright and close to neutral. The debug font is white with a
/// dark outline; the scene content around the HUD in these frames is coloured
/// (foliage, lamplight, sky), so the saturation bound is what separates them.
const TEXT_MIN_CHANNEL: u8 = 190;
const TEXT_MAX_SATURATION: u8 = 28;

/// User-supplied mask and console frame directory.
fn frames_directory() -> Option<PathBuf> {
    std::env::var_os("LYCORIS_CAPTURE_FIXTURES").map(PathBuf::from)
}

fn region<'a>(mask: &'a Mask, prefix: &str, width: u32, height: u32) -> io::Result<&'a MaskRegion> {
    mask.applicable(width, height)
        .into_iter()
        .find(|region| region.name.starts_with(prefix))
        .ok_or_else(|| {
            io::Error::other(format!("no {prefix} region measured for {width}x{height}"))
        })
}

fn is_text(pixel: [u8; 4]) -> bool {
    let low = pixel[0].min(pixel[1]).min(pixel[2]);
    let high = pixel[0].max(pixel[1]).max(pixel[2]);
    low >= TEXT_MIN_CHANNEL && high - low <= TEXT_MAX_SATURATION
}

/// The band searched around each rectangle, in 640x224 coordinates; the y
/// bounds are doubled for the 640x448 frame, exactly as the rectangles are.
/// Each band is wider and taller than its rectangle, so text that had escaped
/// the rectangle would be found.
const BANDS: [(&str, [u32; 4]); 3] = [
    ("hud_statistics", [0, 0, 360, 58]),
    ("hud_map_num", [455, 24, 640, 66]),
    ("hud_cd_status", [380, 204, 610, 224]),
];

#[test]
fn the_reference_mask_parses_and_covers_both_console_frame_sizes() -> io::Result<()> {
    let Some(directory) = frames_directory() else {
        return Ok(());
    };
    let mask = Mask::load(&directory.join("debug-hud.mask.json"))?;
    assert_eq!(mask.regions.len(), 6);
    assert_eq!(mask.frame_sizes(), vec![[640, 224], [640, 448]]);
    assert!(mask.note.contains("HUD"));

    // Every region names what it excludes; a rectangle with no reason is a
    // rectangle nobody can review.
    for region in &mask.regions {
        assert!(!region.note.is_empty(), "{} has no note", region.name);
    }

    // 344x56 + 170x38 + 170x13 and the same rectangles at doubled height.
    let half = mask.coverage(640, 224)?;
    assert_eq!(half.masked_pixels(), 19_264 + 6_460 + 2_210);
    assert_eq!(half.measured_pixels(), 640 * 224 - 27_934);
    assert_eq!(half.regions().len(), 3);
    let full = mask.coverage(640, 448)?;
    assert_eq!(full.masked_pixels(), 38_528 + 12_920 + 4_420);
    assert_eq!(full.regions().len(), 3);

    // The two sizes cover the same columns; only the rows differ, because the
    // interlaced frame-mode picture stores half the lines.
    for (prefix, _) in BANDS {
        let small = region(&mask, prefix, 640, 224)?;
        let large = region(&mask, prefix, 640, 448)?;
        assert_eq!((small.x, small.width), (large.x, large.width), "{prefix}");
        assert_eq!(small.y * 2, large.y, "{prefix}");
        assert_eq!(small.height * 2, large.height, "{prefix}");
    }

    // A size the mask was not measured for is refused, never scaled into.
    assert!(mask.coverage(640, 480).is_err());
    Ok(())
}

#[test]
fn every_hud_glyph_pixel_on_every_gameplay_frame_is_inside_its_rectangle() -> io::Result<()> {
    let Some(directory) = frames_directory() else {
        return Ok(());
    };
    let mask = Mask::load(&directory.join("debug-hud.mask.json"))?;
    for stem in GAMEPLAY_FRAMES {
        let path = directory.join(format!("{stem}.png"));
        let frame = Rgba8::load(&path)?;
        let (width, height) = (frame.width(), frame.height());
        assert_eq!(width, 640, "{stem}");
        let scale = height / 224;
        assert!(scale == 1 || scale == 2, "{stem} is {width}x{height}");
        let coverage = mask.coverage(width, height)?;

        for (prefix, band) in BANDS {
            let rectangle = region(&mask, prefix, width, height)?;
            let (x0, y0, x1, y1) = (band[0], band[1] * scale, band[2], band[3] * scale);
            let mut inside = 0u32;
            let mut escaped = Vec::new();
            for y in y0..y1.min(height) {
                for x in x0..x1.min(width) {
                    let Some(pixel) = frame.pixel(x, y) else {
                        return Err(io::Error::other(format!("{stem}: no pixel at {x},{y}")));
                    };
                    if !is_text(pixel) {
                        continue;
                    }
                    if rectangle.contains(x, y) {
                        inside += 1;
                        assert!(coverage.is_masked(x, y), "{stem} {prefix} ({x},{y})");
                    } else {
                        escaped.push((x, y));
                    }
                }
            }
            assert!(
                escaped.is_empty(),
                "{stem}: {} glyph pixels in the {prefix} band fall outside the rectangle, first \
                 at {:?}",
                escaped.len(),
                escaped.first()
            );
            // The rectangle is over the text, not merely somewhere empty.
            assert!(
                inside >= 100,
                "{stem}: only {inside} glyph pixels inside {prefix}; the rectangle may have \
                 drifted off the HUD"
            );
        }
    }
    Ok(())
}
