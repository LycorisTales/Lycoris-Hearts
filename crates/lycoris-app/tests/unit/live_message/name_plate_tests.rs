use super::{tests::usa_font, *};
use lycoris_engine::message::window::{NameDispParam, NameDispSnapshot, NamePlateSnapshot};
use lycoris_render::overlay::TextureRef;

/// Five roster glyph ids, as the talk command copies them.
fn name_words() -> [u16; 16] {
    let mut words = [0; 16];
    words[..5].copy_from_slice(&[0x006C, 0x007D, 0x007F, 0x0087, 0x0090]);
    words
}

/// A record six updates into its appearance: 128 texels wide,
/// corner alphas 60 and 36; the text alpha is set by hand.
fn record(mirror: bool) -> NamePlateSnapshot {
    NamePlateSnapshot {
        state: 2,
        x: if mirror { 300 } else { -300 },
        y: 118,
        mirror,
        width: 128,
        plate_alpha: [60, 36],
        text_alpha: 64,
        shadow_alpha: 25,
        text: NameDispParam {
            character: 3,
            mirror,
            y: 118,
            name: Some(name_words()),
            ..NameDispParam::default()
        },
        dropped_glyphs: 0,
    }
}

fn routed_snapshot(
    plates: [Option<NamePlateSnapshot>; 2],
) -> lycoris_engine::message::MessageSnapshot {
    let mut snapshot = super::tests::published_snapshot(PageStyle::default(), 0);
    snapshot.page = None;
    snapshot.windows.name_disp_routed = true;
    snapshot.windows.name_disp = Some(NameDispSnapshot { record: 1, plates });
    snapshot
}

fn plate_texture() -> TextureRef {
    TextureRef {
        key: TextureKey { id: 1, revision: 1 },
        uv: [0.0, 0.25, 0.5, 0.75],
    }
}

fn compose_routed(
    snapshot: &lycoris_engine::message::MessageSnapshot,
    font: &Font,
) -> io::Result<LiveMessageOverlay> {
    compose_published(
        snapshot,
        None,
        &PublishedNamePlate {
            name: &[],
            simple_packet: None,
            local_tiles: None,
            // The record's own latched side is what is drawn.
            mirrored: true,
            texture: Some(plate_texture()),
        },
        None,
        None,
        font,
        ATLAS_FIRST_KEY,
        0,
        None,
    )
}

/// Setting the text: the plate keeps 256 until the name's
/// right edge plus 60 passes it.
#[test]
fn name_plate_full_width_stretches_past_256_only() {
    assert_eq!(name_plate_full_width(None), 256);
    assert_eq!(name_plate_full_width(Some(80)), 256);
    assert_eq!(name_plate_full_width(Some(196)), 256);
    assert_eq!(name_plate_full_width(Some(197)), 257);
    assert_eq!(name_plate_full_width(Some(300)), 360);
}

/// The plate's position: +20 from the anchor, or the
/// name's width and 20 left of it on the mirrored side.
#[test]
fn name_text_starts_twenty_from_the_anchor_on_either_side() {
    assert_eq!(name_text_start(-300, false, 80), -280);
    assert_eq!(name_text_start(300, true, 80), 200);
}

/// The sprite is the record's width in texels with the record's corner
/// alphas; a mirrored one starts its full width left of the anchor and a
/// stretched one scales x by full / 256.
#[test]
fn name_plate_sprite_follows_the_record() -> io::Result<()> {
    let plain = name_plate_sprite(&record(false), 256)?;
    assert_eq!(plain.position, [-300, 118]);
    assert_eq!(plain.size, [128, NAME_PLATE_HEIGHT]);
    assert_eq!(plain.scale, [1.0, 1.0]);
    assert_eq!(
        plain.corners,
        [0x3C80_8080, 0x2480_8080, 0x3C80_8080, 0x2480_8080]
    );
    assert_eq!(
        name_plate_wipe_uv(plate_texture().uv, 128),
        [0.0, 0.25, 0.25, 0.75]
    );
    assert_eq!(
        name_plate_wipe_uv(plate_texture().uv, 256),
        plate_texture().uv
    );

    let mirrored = name_plate_sprite(&record(true), 256)?;
    assert_eq!(mirrored.position, [44, 118]);

    let stretched = name_plate_sprite(&record(true), 320)?;
    assert_eq!(stretched.position, [-20, 118]);
    assert_eq!(stretched.scale, [1.25, 1.0]);
    let item = stretched
        .item(Some(plate_texture()), overlay::priority::NAME_PLATE, 0)?
        .ok_or_else(|| other("no plate item"))?;
    assert_eq!(item.rect, [-20.0, 118.0, 160.0, 30.0]);
    Ok(())
}

/// The routed plate is drawn from window 6's record alone: the wipe's
/// width and corner alphas on the sprite, the text ramp's alpha in each
/// glyph and its shadow sprite two units right and down, one priority back.
#[test]
fn routed_name_plate_draws_the_wipe_the_ramp_and_the_shadow() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let out = compose_routed(&routed_snapshot([None, Some(record(false))]), &font)?;
    let plate = out
        .items
        .iter()
        .find(|item| item.priority == overlay::priority::NAME_PLATE)
        .ok_or_else(|| other("no plate background"))?;
    assert_eq!(plate.rect, [-300.0, 118.0, 128.0, 30.0]);
    assert_eq!(
        plate.corners,
        [0x3C80_8080, 0x2480_8080, 0x3C80_8080, 0x2480_8080]
    );
    assert_eq!(
        plate.texture.map(|texture| texture.uv),
        Some([0.0, 0.25, 0.25, 0.75])
    );
    let names: Vec<_> = out
        .items
        .iter()
        .filter(|item| item.priority == NAME_TEXT_PRIORITY)
        .collect();
    let shadows: Vec<_> = out
        .items
        .iter()
        .filter(|item| item.priority == NAME_TEXT_PRIORITY + 1)
        .collect();
    assert_eq!(names.len(), 5);
    assert_eq!(shadows.len(), 5);
    assert_eq!(names[0].rect[0], -280.0);
    for (glyph, shadow) in names.iter().zip(&shadows) {
        assert_eq!(glyph.corners, [0x4021_5A80; 4]);
        assert_eq!(shadow.corners, [0x1901_0101; 4]);
        assert_eq!(
            shadow.rect,
            [
                glyph.rect[0] + 2.0,
                glyph.rect[1] + 2.0,
                glyph.rect[2],
                glyph.rect[3]
            ]
        );
        assert!(shadow.sequence < glyph.sequence);
    }
    for code in [
        "overlay.name-transition-unresolved",
        "overlay.name-text-shadow-not-composited",
        "overlay.name-side-display-mode",
    ] {
        assert!(
            out.diagnostics.iter().all(|entry| entry.code != code),
            "{code} is closed on the routed path"
        );
    }
    Ok(())
}

/// The mirrored record ends its name 20 left of the anchor and hangs its
/// sprite from anchor - 256, whatever side the caller's live bust-up says.
#[test]
fn routed_mirrored_name_plate_right_justifies_the_name() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let out = compose_routed(&routed_snapshot([None, Some(record(true))]), &font)?;
    let plate = out
        .items
        .iter()
        .find(|item| item.priority == overlay::priority::NAME_PLATE)
        .ok_or_else(|| other("no plate background"))?;
    assert_eq!(plate.rect, [44.0, 118.0, 128.0, 30.0]);
    let last = out
        .items
        .iter()
        .filter(|item| item.priority == NAME_TEXT_PRIORITY)
        .map(|item| item.rect[0] + item.rect[2])
        .fold(f64::MIN, f64::max);
    assert_eq!(last, 280.0);
    Ok(())
}

/// Both records are live while a new name takes over: the leaving plate is
/// submitted first. A plate outlives the dialogue window, and a record whose
/// text this tick does not publish is left out whole.
#[test]
fn routed_name_plates_draw_both_records_and_outlive_the_window() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let mut leaving = record(false);
    leaving.state = 4;
    leaving.width = 256;
    leaving.plate_alpha = [80, 16];
    let mut snapshot = routed_snapshot([Some(leaving), Some(record(false))]);
    let out = compose_routed(&snapshot, &font)?;
    let plates: Vec<_> = out
        .items
        .iter()
        .filter(|item| item.priority == overlay::priority::NAME_PLATE)
        .collect();
    assert_eq!(plates.len(), 2);
    assert_eq!(plates[0].rect[2], 256.0);
    assert_eq!(plates[1].rect[2], 128.0);
    assert!(plates[0].sequence < plates[1].sequence);
    assert_eq!(
        out.runs
            .iter()
            .filter(|run| run.priority == NAME_TEXT_PRIORITY)
            .count(),
        2
    );

    // The dialogue window has closed; the plate is still running out.
    snapshot.file_slot = -1;
    snapshot.name_window = None;
    assert!(!snapshot.window_open());
    let out = compose_routed(&snapshot, &font)?;
    assert_eq!(
        out.items
            .iter()
            .filter(|item| item.priority == overlay::priority::NAME_PLATE)
            .count(),
        2
    );

    // A retained packet continues to draw after the talk changes or closes.
    let mut packet = record(false);
    packet.text = NameDispParam {
        simple: true,
        simple_packet: 7,
        ..NameDispParam::default()
    };
    packet.state = 4;
    let mut switched = routed_snapshot([Some(packet), Some(record(false))]);
    switched.windows.name_packets[0] = Some(lycoris_engine::message::window::NamePacket {
        packet: std::sync::Arc::from([2, 0, 0, 0, 0, 0, 0, 0, 0x6c, 0, 0x7d, 0, 0, 0]),
        local_tiles: None,
    });
    for closed in [false, true] {
        if closed {
            switched.file_slot = -1;
            switched.name_window = None;
        }
        let out = compose_routed(&switched, &font)?;
        assert_eq!(
            out.items
                .iter()
                .filter(|item| item.priority == overlay::priority::NAME_PLATE)
                .count(),
            2
        );
        let counts: Vec<_> = out
            .runs
            .iter()
            .filter(|run| run.priority == NAME_TEXT_PRIORITY)
            .map(|run| run.total)
            .collect();
        assert_eq!(counts, [2, 5]);
    }
    let out = compose_routed(&routed_snapshot([None, Some(packet)]), &font)?;
    assert!(out.items.is_empty());
    assert!(
        out.diagnostics
            .iter()
            .any(|entry| entry.code == "overlay.name-record-text-unresolved")
    );
    Ok(())
}
