use super::*;
use lycoris_engine::message::{FixedPitch, layout};
use lycoris_formats::font::GlyphSlot;
use lycoris_render::overlay::{Placement, PlaneRect, TextureRef};

/// The console's own draw target, which is the primitive plane's surface.
fn placement() -> io::Result<Placement> {
    Placement::draw_target(overlay::AA_SIZE)
}

/// A glyph quad at one plane rectangle, with a texture reference the
/// placement arithmetic never looks at.
fn quad(rect: PlaneRect) -> text_layout::GlyphQuad {
    text_layout::GlyphQuad {
        rect,
        slot: GlyphSlot {
            source: 0,
            page: 1,
            half: 0,
            index: 0,
        },
        word: 0x0010,
        colour: 0x8080_8080,
        texture: TextureRef {
            key: TextureKey { id: 1, revision: 1 },
            uv: [0.0, 0.0, 1.0, 1.0],
        },
        draw_index: 0,
    }
}

#[test]
fn a_synthetic_page_places_glyphs_on_create_sprts_own_boxes() -> io::Result<()> {
    let stream: Vec<u8> = vec![
        0x04, 0x20, 0xb2, 0xff, 0xbe, 0x00, // 04 20 absolute (-78, 190)
        0x6c, 0x00, 0x7d, 0x00, 0x7f, 0x00, 0x87, 0x00, // four glyphs
    ];
    let tokens = walk_tokens(&stream, 0, MAX_TOKENS)?;
    let style = PageStyle {
        colour: 0x805F_696A,
        shadow: 0,
        dimensions: Dimensions::DIALOGUE_2005,
        speed: 0,
        font_page: 1,
    };
    let page = layout::layout_page(&tokens, style, [0, 0], &FixedPitch);
    assert_eq!(page.drawn, 4);
    assert_eq!(
        lycoris_engine::message::glyph_box(style.dimensions),
        [22, 44]
    );
    for (index, placed) in page
        .lines
        .iter()
        .flat_map(|line| line.glyphs.iter())
        .enumerate()
    {
        let rect = text_layout::glyph_rect(placed);
        assert_eq!(
            rect,
            PlaneRect {
                x: -78 + 22 * index as i32,
                y: 190 - 44,
                width: 22,
                height: 44,
            },
            "glyph {index}"
        );
    }

    let line = page
        .lines
        .first()
        .ok_or_else(|| io::Error::other("no line"))?;
    assert_eq!(line.width, 88);
    assert_eq!(line.centre_x(), -44);
    // Only the tokens before the cursor are revealed, and both a glyph and
    // an `01` space count.
    assert_eq!(revealed_before(&tokens, Some(10)), 2);
    assert_eq!(revealed_before(&tokens, None), 4);
    Ok(())
}

/// The plane rectangle a computed quad lands on is the console's own GS
/// words, checked against savestate 5's first dialogue sprite.
///
/// `5 - 500_13 Mid Scene`'s `PR_SPRT[0]` holds `XYZ0 = (31645, 34793)` and
/// `XYZ1 = (31962, 35403)` in 12.4 with `XYOFFSET (28160, 29440)`. The quad
/// for the page's own origin has to reproduce all four to the texel.
#[test]
fn the_computed_box_reproduces_the_consoles_own_sprite_words() -> io::Result<()> {
    let placement = placement()?;
    let sprite = LiveSprite {
        address: 0x00BF_D950,
        xy0: [31645, 34793],
        xy1: [31962, 35403],
        uv0: [2048, 0],
        uv1: [2560, 512],
        rgbaq: 0x805F_696A,
    };
    let computed = quad(PlaneRect {
        x: -78,
        y: 146,
        width: 22,
        height: 44,
    });
    let deviation = placement_check(
        std::slice::from_ref(&computed),
        std::slice::from_ref(&sprite),
        &placement,
        [28160, 29440],
    );
    assert_eq!(deviation, Some(0.0));
    // And the inverse recovers the plane units the layout started from.
    let rect = sprite.draw_rect([28160, 29440]);
    assert_eq!(plane_unit_at(&placement, rect[0], 0), Some(-78));
    assert_eq!(plane_unit_at(&placement, rect[1], 1), Some(146));
    // `UV1 = UV0 + 0x200` on both axes: the whole 32x32 cell.
    assert_eq!(sprite.texture_cell(), Some([4, 0]));
    Ok(())
}

/// `plane_unit_at` is the exact inverse of `Placement::plane_edge` wherever
/// one exists, and answers `None` where none does.
#[test]
fn the_plane_inverse_round_trips() -> io::Result<()> {
    let placement = placement()?;
    for axis in 0..2 {
        for unit in -320..=320 {
            let pixel = placement.plane_edge(f64::from(unit), axis);
            assert_eq!(
                plane_unit_at(&placement, pixel, axis),
                Some(unit),
                "axis {axis} unit {unit}"
            );
        }
    }
    // A pixel a quarter of a plane unit off no integer unit maps to.
    assert_eq!(plane_unit_at(&placement, 217.9, 0), None);
    Ok(())
}

#[test]
fn the_name_run_starts_at_the_refresh_offsets() {
    let position = [-300, 118];
    let (dimensions, y_offset) = name_text_geometry(lycoris_core::GameBuild::Usa);
    let box_height = lycoris_engine::message::glyph_box(dimensions)[1];
    assert_eq!(box_height, 44);
    let origin = [
        position[0] + NAME_TEXT_X_OFFSET,
        position[1] + y_offset + box_height,
    ];
    // Savestate 5's own name sprites start at plane (-280, 112) with the
    // baseline at 156, which is exactly this.
    assert_eq!(origin, [-280, 156]);
    assert_eq!(origin[1] - box_height, 112);
}

#[test]
fn a_mirrored_name_right_justifies_its_drawn_sprite_span() -> io::Result<()> {
    let stream = [
        0x01, 0x00, // leading logical space: no PR_SPRT
        0x6c, 0x00, 0x7d, 0x00, 0x7f, 0x00, 0x87, 0x00, // four glyphs
        0x01, 0x00, // trailing logical space: no PR_SPRT
    ];
    let tokens = walk_tokens(&stream, 0, MAX_TOKENS)?;
    let rect = name_plate_rect(118, true);
    assert_eq!(rect.x + rect.width, NAME_PLATE_X_MIRRORED);
    let (dimensions, y_offset) = name_text_geometry(lycoris_core::GameBuild::Usa);
    let box_height = lycoris_engine::message::glyph_box(dimensions)[1];
    let mut page = layout::layout_page(
        &tokens,
        PageStyle {
            colour: NAME_TEXT_COLOUR,
            shadow: NAME_TEXT_SHADOW,
            dimensions,
            speed: 0,
            font_page: NAME_TEXT_FONT_PAGE,
        },
        [rect.x + NAME_TEXT_X_OFFSET, rect.y + y_offset + box_height],
        &FixedPitch,
    );
    assert_eq!(
        right_justify_name_sprites(&mut page, NAME_PLATE_X_MIRRORED),
        Some(106)
    );
    let boxes: Vec<[i32; 2]> = page
        .revealed_glyphs(usize::MAX)
        .filter(|placed| placed.kind == lycoris_engine::message::layout::DrawKind::Glyph)
        .map(|placed| {
            [
                placed.x,
                placed.x + lycoris_engine::message::glyph_box(placed.dimensions)[0],
            ]
        })
        .collect();
    assert_eq!(boxes.first().copied(), Some([192, 214]));
    assert_eq!(boxes.last().copied(), Some([258, 280]));
    assert_eq!(
        boxes.last().map(|bbox| bbox[1]),
        Some(NAME_PLATE_X_MIRRORED - NAME_TEXT_X_OFFSET),
        "the final drawn edge reaches the native position.x - 20 anchor"
    );
    Ok(())
}

#[test]
fn the_runs_are_in_the_engines_submission_order() {
    let rect = PlaneRect {
        x: 0,
        y: 0,
        width: 22,
        height: 44,
    };
    let texture = TextureRef {
        key: TextureKey { id: 1, revision: 1 },
        uv: [0.0, 0.0, 1.0, 1.0],
    };
    let mut items = vec![
        overlay::glyph_quad_at(
            rect,
            0x8080_8080,
            texture,
            overlay::priority::TALK_CURSOR,
            5,
        ),
        overlay::glyph_quad_at(rect, 0x8080_8080, texture, NAME_TEXT_PRIORITY, 1),
        overlay::fade_quad([0x5500_0000; 4], 9),
        overlay::glyph_quad_at(
            rect,
            0x8080_8080,
            texture,
            overlay::priority::TALK_CURSOR,
            4,
        ),
        overlay::glyph_quad_at(rect, 0x8080_8080, texture, NAME_TEXT_PRIORITY, 0),
    ];
    overlay::submission_order(&mut items);
    let order: Vec<(u16, u32)> = items
        .iter()
        .map(|item| (item.priority, item.sequence))
        .collect();
    assert_eq!(
        order,
        vec![(95, 0), (95, 1), (50, 4), (50, 5), (10, 9)],
        "descending priority, creation index within one"
    );
    // Every glyph is flat, so the whole list can be finished by the integer
    // oracle; none of them is gouraud.
    assert!(items.iter().all(overlay::OverlayItem::flat));
}

/// A glyph whose page the frame did not upload is reported, never drawn
/// with a substituted cell.
#[test]
fn an_unuploaded_page_is_reported_rather_than_substituted() -> io::Result<()> {
    let stream: Vec<u8> = vec![0x6c, 0x00, 0x7d, 0x00];
    let tokens = walk_tokens(&stream, 0, MAX_TOKENS)?;
    let page = layout::layout_page(&tokens, PageStyle::default(), [0, 0], &FixedPitch);
    let mut missing = Vec::new();
    let quads = text_layout::page_quads(&page, &AtlasSet::default(), page.drawn, &mut missing)?;
    assert!(quads.is_empty());
    assert_eq!(missing.len(), 2);
    // Both name their routed slot, which is `font::glyph_page_slot`'s.
    assert_eq!(
        missing.first().and_then(|(_, slot)| *slot),
        font::glyph_page_slot(0x006c, 1)
    );
    Ok(())
}

// ------------------------------------------------- live sprite sequences

/// Savestate 5's extracted EE memory, or `None` with a printed reason.
pub(super) fn state_five() -> io::Result<Option<Vec<u8>>> {
    let Some(root) = std::env::var_os("LYCORIS_APP_REFERENCES") else {
        eprintln!("skipped: set LYCORIS_APP_REFERENCES for dialogue memory comparisons");
        return Ok(None);
    };
    std::fs::read(std::path::PathBuf::from(root).join("messages/dialogue/eeMemory.bin")).map(Some)
}

/// The talk cursor's sequence, evaluated from the console's own resident
/// PAF at the console's own clock, must reproduce the console's own
/// primitive word for word — position, uv, origin, size and colour.
#[test]
fn the_live_talk_cursor_reproduces_its_console_primitive() -> io::Result<()> {
    let Some(memory) = state_five()? else {
        return Ok(());
    };
    let image = EeMemory::new(&memory)?;
    let state = LiveMessageState::read(&image, &live::LiveLimits::default())?;
    let control = state
        .control
        .ok_or_else(|| other("savestate 5 has no talk primitive control"))?;
    assert_ne!(control.cursor, 0, "the cursor helper is live");
    assert_eq!(control.cursor_mode, 2, "page wait raises mode 2");
    let slots = live::paf_slots(&image)?;
    let talk_slot = slots
        .iter()
        .find(|slot| slot.slot as u32 == paf::TALK_PAF_SLOT)
        .ok_or_else(|| other("no PAF slot 3"))?;
    assert_eq!(
        talk_slot.file,
        paf::PAF_DISC_FILE,
        "PAF slots read disc 203"
    );
    assert!(talk_slot.data.is_some(), "slot 3 is resident");
    let anims = live::prim_anims(&image, MAX_PRIM_ANIMS)?;
    let anim = anims
        .iter()
        .find(|anim| anim.id == control.cursor_slot)
        .ok_or_else(|| other("no live sequence carries the cursor's id"))?;
    let report = sequence_report(&image, &slots, anim, "talk-cursor", "test")?;
    let identity = report
        .paf
        .ok_or_else(|| other("the PAF was not identified"))?;

    assert_eq!(identity.slot as u32, paf::TALK_PAF_SLOT);
    assert_eq!(identity.member, usize::from(control.cursor_mode));
    assert_eq!(report.duration, 30.0);
    assert_eq!(
        report.pending_agrees,
        Some(true),
        "prim anim seq+0x40 is the first block the clock has not reached"
    );
    assert_eq!(report.priority, Some(50), "SetPriority(50), 0x003129A8");
    assert!(report.flat, "the cursor's one colour is 0x80808080");
    let primitive = report
        .primitives
        .first()
        .ok_or_else(|| other("the sequence has no primitive"))?;
    assert!(
        primitive.disagreements.is_empty(),
        "the evaluation disagrees with the console: {:?}",
        primitive.disagreements
    );
    assert!(primitive.agreements >= 5, "every set field is compared");
    // The fields message-runtime.md §5 read off the savestate by hand.
    assert_eq!(primitive.live_origin, [12, 12]);
    assert_eq!(primitive.live_size, [24, 24]);
    assert_eq!(primitive.live_colours, vec![0x8080_8080]);
    assert_eq!(
        primitive.live_position[0], 300,
        "SetCursorMode's own x, unmoved by the sequence"
    );
    assert!(
        (208..=220).contains(&primitive.live_position[1]),
        "the sequence steps 2 units up every 5 frames over 30 from y 220"
    );
    Ok(())
}

/// The cursor's own box, placed through the same rule every other 2-D item
/// takes. `overlay-pass.md` pins the 640x480 case; this is the console's
/// 576x416 draw target with the live y the sequence left.
#[test]
fn the_live_talk_cursor_box_places_through_the_plane_rule() -> io::Result<()> {
    let Some(memory) = state_five()? else {
        return Ok(());
    };
    let image = EeMemory::new(&memory)?;
    let state = LiveMessageState::read(&image, &live::LiveLimits::default())?;
    let control = state
        .control
        .ok_or_else(|| other("savestate 5 has no talk primitive control"))?;
    let slots = live::paf_slots(&image)?;
    let anims = live::prim_anims(&image, MAX_PRIM_ANIMS)?;
    let anim = anims
        .iter()
        .find(|anim| anim.id == control.cursor_slot)
        .ok_or_else(|| other("no live sequence carries the cursor's id"))?;
    let report = sequence_report(&image, &slots, anim, "talk-cursor", "test")?;
    let primitive = report
        .primitives
        .first()
        .ok_or_else(|| other("the sequence has no primitive"))?;
    // The sprite's own rectangle: position - origin, extended by size.
    let x0 = i32::from(primitive.live_position[0]) - i32::from(primitive.live_origin[0]);
    let y0 = i32::from(primitive.live_position[1]) - i32::from(primitive.live_origin[1]);
    let rect = PlaneRect {
        x: x0,
        y: y0,
        width: i32::from(primitive.live_size[0]),
        height: i32::from(primitive.live_size[1]),
    };
    let placement = placement()?;
    let drawn = placement.plane_rect(rect);
    // The plane is 640x480 over a 576x416 target, so the box shrinks by
    // 576/640 and 416/480 and stays inside the target.
    assert!(drawn.x0 >= 0.0 && drawn.x1 <= f64::from(overlay::AA_SIZE[0]));
    assert!(drawn.y0 >= 0.0 && drawn.y1 <= f64::from(overlay::AA_SIZE[1]));
    assert!(
        (drawn.x1 - drawn.x0 - 24.0 * 576.0 / 640.0).abs() < 0.1,
        "the width scales by the antialias magnitude"
    );
    // And the mapping inverts: the left edge is the plane unit it came from.
    assert_eq!(plane_unit_at(&placement, drawn.x0, 0), Some(x0));
    Ok(())
}

/// The name plate's background is authored by `Init`, not by a PAF, and
/// its four corner colours make it a gouraud quad the integer oracle
/// refuses. Both are findings this wave corrects.
#[test]
fn the_name_plate_background_is_code_authored_and_gouraud() -> io::Result<()> {
    let Some(memory) = state_five()? else {
        return Ok(());
    };
    let image = EeMemory::new(&memory)?;
    let state = LiveMessageState::read(&image, &live::LiveLimits::default())?;
    let window = state
        .name_windows
        .iter()
        .find(|window| window.helper != 0)
        .ok_or_else(|| other("savestate 5 has no live name window"))?;
    let sprite = LiveSpriteG::read(&image, window.address + NAME_PLATE_SPRITE_OFFSET)?;
    assert_eq!(sprite.stride, 0x50, "the four-corner sprite gx class");
    assert_eq!(sprite.helper, window.helper, "Init attaches it to +0x04");
    assert_eq!(sprite.depth, 97, "SetPriority(97), 0x0031B044");
    assert_eq!(
        sprite.position,
        [
            i16::try_from(window.position[0]).map_err(io::Error::other)?,
            i16::try_from(window.position[1]).map_err(io::Error::other)?
        ],
        "RefreshPrimPosition stores +0x17C/+0x180 into the sprite"
    );
    assert_eq!(sprite.source_uv, [0, 193], "Init's own literals");
    assert_eq!(sprite.scale, [1.0, 1.0]);
    assert_eq!(sprite.colours.len(), 4);
    assert!(!sprite.flat(), "the plate's alpha is a vertical ramp");
    // No live sequence owns it: every PAF sequence's primitives are
    // elsewhere.
    let slots = live::paf_slots(&image)?;
    for anim in live::prim_anims(&image, MAX_PRIM_ANIMS)? {
        for index in 0..usize::from(anim.primitive_count) {
            if let Some(address) = anim.primitive_address(&image, index)? {
                assert_ne!(
                    address, sprite.address,
                    "the name plate's background is not in a PAF pool"
                );
            }
        }
    }
    let _ = slots;
    Ok(())
}

#[test]
fn no_savestate_has_a_live_balloon() -> io::Result<()> {
    let Some(memory) = state_five()? else {
        return Ok(());
    };
    let image = EeMemory::new(&memory)?;
    let state = LiveMessageState::read(&image, &live::LiveLimits::default())?;
    let control = state
        .control
        .ok_or_else(|| other("savestate 5 has no talk primitive control"))?;
    assert_eq!(
        control.balloon, 0,
        "talk primitive control+0x04 is CreateBalloon's own helper"
    );
    Ok(())
}

#[test]
fn the_balloon_members_parse_out_of_the_resident_archive() -> io::Result<()> {
    let Some(memory) = state_five()? else {
        return Ok(());
    };
    let image = EeMemory::new(&memory)?;
    let slots = live::paf_slots(&image)?;
    let slot = slots
        .iter()
        .find(|slot| slot.slot as u32 == paf::TALK_PAF_SLOT)
        .ok_or_else(|| other("no PAF slot 3"))?;
    let archive = slot
        .data
        .ok_or_else(|| other("PAF slot 3 is not resident"))?;
    let size = usize::try_from(slot.size).map_err(io::Error::other)?;
    let bytes = image.bytes(archive, size)?;
    let kods = lycoris_formats::kods::Kods::parse(bytes, 0)?;
    for member in [2usize, 3, 4] {
        let offset = kods
            .internal_address(member)?
            .ok_or_else(|| other("a talk PAF member is absent"))?;
        let block = paf::Paf::parse(bytes, offset, &paf::Limits::default())?;
        assert!(block.primitive_count > 0);
        assert!(block.last_block_agrees());
        assert!(block.back_links_agree());
        assert!(block.timestamps_ascend());
    }
    Ok(())
}

#[test]
fn the_live_texture_slots_are_the_system_page_and_disc_file_190() -> io::Result<()> {
    let Some(memory) = state_five()? else {
        return Ok(());
    };
    let image = EeMemory::new(&memory)?;
    let pages = LivePageTable::read(&image)?
        .ok_or_else(|| other("gpCPrimitiveGroup is null in savestate 5"))?;
    assert!(pages.count > 0);
    let loaded: Vec<_> = (0..pages.count)
        .filter_map(|slot| pages.slot(&image, slot).ok().flatten())
        .filter(LivePageSlot::loaded)
        .collect();
    let system = loaded
        .iter()
        .find(|entry| entry.slot == paf::SYSTEM_TEXTURE_SLOT)
        .ok_or_else(|| other("slot 0 carries no page"))?;
    assert_eq!(
        system.data, 0x0035_BD00,
        "AttachTexture(0, 0xFFFF, ucSystemTextureDat), 0x002D2240"
    );
    assert_eq!(system.file, 0, "an attached buffer, not a disc file");
    assert_eq!(
        system.psm,
        paf::PSMT8H,
        "SetTextureInf remaps a PSMT8 page attached with 0xFFFF (0x00330E98)"
    );
    // `TEX0`'s TW/TH are the FIS image header's own log2 pair.
    assert_eq!((system.tex0 >> 26) & 0xF, 9, "TW: 512 texels");
    assert_eq!((system.tex0 >> 30) & 0xF, 8, "TH: 256 texels");
    // The other loaded slot the dialogue window uses comes off the disc.
    let disc = loaded
        .iter()
        .find(|entry| entry.file != 0)
        .ok_or_else(|| other("no disc-loaded 2-D texture slot"))?;
    assert_eq!(
        paf::texture_disc_file(disc.file - paf::TEXTURE_DISC_FILE_BASE),
        Some(lycoris_core::DiskIndex(disc.file)),
        "every loaded slot is one of the thirteen 2-D texture archives"
    );
    assert_eq!(disc.file, 190, "the name plate's page, texture index 1");
    // And the page itself decodes.
    let (_, page) = pages
        .page(&image, paf::SYSTEM_TEXTURE_SLOT)?
        .ok_or_else(|| other("slot 0 decoded to nothing"))?;
    assert_eq!(page.dimensions(MAX_PAGE_BYTES)?, [512, 256]);
    Ok(())
}

/// The talk cursor, composited: its geometry from the resident PAF and its
/// texels from the 2-D texture page its own slot-8 command selects.
#[test]
fn the_live_talk_cursor_composites_from_the_console_s_own_page() -> io::Result<()> {
    let Some(memory) = state_five()? else {
        return Ok(());
    };
    let image = EeMemory::new(&memory)?;
    let state = LiveMessageState::read(&image, &live::LiveLimits::default())?;
    let control = state
        .control
        .ok_or_else(|| other("savestate 5 has no talk primitive control"))?;
    let slots = live::paf_slots(&image)?;
    let anims = live::prim_anims(&image, MAX_PRIM_ANIMS)?;
    let anim = anims
        .iter()
        .find(|anim| anim.id == control.cursor_slot)
        .ok_or_else(|| other("no live sequence carries the cursor's id"))?;
    let pages = LivePageTable::read(&image)?;
    let composed = compose_sequence(
        &image,
        pages.as_ref(),
        &slots,
        anim,
        paf::CURSOR_SEED_ATTRIBUTE,
        overlay::priority::TALK_CURSOR,
        0,
    )?;
    assert_eq!(
        composed.items.len(),
        1,
        "one primitive, one quad: {:?}",
        composed.notes
    );
    assert_eq!(composed.images.len(), 1);
    let item = &composed.items[0];
    assert_eq!(item.priority, overlay::priority::TALK_CURSOR);

    assert_eq!(item.rect, [288.0, 200.0, 24.0, 24.0]);
    assert_eq!(item.corners, [0x8080_8080; 4]);
    assert!(item.flat(), "the integer oracle can finish it");
    assert_eq!(item.blend, lycoris_render::blend::BlendMode::Alpha);
    let texture = item
        .texture
        .ok_or_else(|| other("the quad is untextured"))?;
    let atlas = &composed.images[0];
    assert_eq!(atlas.key, texture.key);
    assert_eq!(atlas.dimensions, [512, 256]);
    // The UV window is the sprite's own source uv and size in whole
    // texels, and the page is the *high* nibble one, so the box carries
    // the advance arrow: transparent at its top-left, inked near its apex.
    assert_eq!(
        texture.uv,
        [472.0 / 512.0, 128.0 / 256.0, 496.0 / 512.0, 152.0 / 256.0]
    );
    let at = |x: usize, y: usize| atlas.pixels[y * 512 + x];
    assert_eq!(at(472, 128)[3], 0);
    assert_ne!(at(490, 129)[3], 0);

    let placement = overlay::Placement::draw_target(overlay::AA_SIZE)?;
    let pixels = item.pixels(&placement);
    let span = pixels
        .span(overlay::AA_SIZE[0], overlay::AA_SIZE[1])
        .ok_or_else(|| other("the cursor is off the draw target"))?;
    for row in span[0]..span[1] {
        for column in span[2]..span[3] {
            if let Some([u, v]) =
                overlay::nearest_texel(item, &placement, [column, row], [512, 256])
            {
                assert!((472..496).contains(&u), "u {u} left its window");
                assert!((128..152).contains(&v), "v {v} left its window");
            }
        }
    }
    Ok(())
}

// ------------------------------------------------------- the name plate

/// The live name window and its embedded background sprite, or `None`.
fn state_five_plate(image: &EeMemory<'_>) -> io::Result<Option<LiveSpriteG>> {
    let state = LiveMessageState::read(image, &live::LiveLimits::default())?;
    let Some(window) = state
        .name_windows
        .iter()
        .find(|window| window.helper != 0)
        .map(|window| window.address)
    else {
        return Ok(None);
    };
    Ok(Some(LiveSpriteG::read(
        image,
        window + NAME_PLATE_SPRITE_OFFSET,
    )?))
}

#[test]
fn the_name_plate_binding_is_the_consoles_own_tex0() -> io::Result<()> {
    let [tcc, tfx, selector, psm] = NAME_PLATE_TEXTURE_PAGE;
    let page = paf::TexturePage {
        page: None,
        psm: u8::try_from(psm).ok(),
        tcc: u8::try_from(tcc).unwrap_or_default(),
        tfx: u8::try_from(tfx).unwrap_or_default(),
        selector,
    };
    // The slot's own PSM is never consulted, because the call names one.
    let binding = page.binding(paf::PSMT8H);
    assert_eq!(binding.psm, paf::PSMT4HL, "PSM 36 is PSMT4HL");
    assert!(binding.four_bit);
    assert_eq!(binding.csa, 1, "CSA = selector & 0x0F");
    assert_eq!(binding.clut_block, 0, "CBP adds (selector & 0xF0) >> 2");
    assert_eq!(binding.tcc, 1);
    assert_eq!(binding.tfx, 0, "MODULATE");
    assert_eq!(binding.nibble, Some(paf::Nibble::Low));
    assert_eq!(binding.clut_entries(), 16);
    assert_eq!(
        binding.first_entry(),
        16,
        "CSA 1 is the second 16-entry slice"
    );

    let Some(memory) = state_five()? else {
        return Ok(());
    };
    let image = EeMemory::new(&memory)?;
    let Some(sprite) = state_five_plate(&image)? else {
        return Err(other("savestate 5 has no live name plate"));
    };
    let block = image.u32_at(sprite.address + SPRITE_PRIMITIVE_OFFSET)?;
    let field = |word: u64, low: u32, bits: u32| (word >> low) & ((1 << bits) - 1);
    let read64 = |at: u32| -> io::Result<u64> {
        Ok(u64::from(image.u32_at(at)?) | (u64::from(image.u32_at(at + 4)?) << 32))
    };
    // The register list is PRIM, RGBAQ, TEX0_2, TEX0_2, ... at 8-byte
    // REGLIST stride: the preload word first, then the draw word.
    let preload = read64(block + 0x20)?;
    let draw = read64(block + 0x28)?;
    assert_eq!(field(draw, 20, 6), u64::from(binding.psm), "draw PSM");
    assert_eq!(field(draw, 56, 5), u64::from(binding.csa), "draw CSA");
    assert_eq!(field(draw, 34, 1), u64::from(binding.tcc), "TCC");
    assert_eq!(field(draw, 35, 2), u64::from(binding.tfx), "TFX");
    assert_eq!(
        field(draw, 61, 3),
        0,
        "the draw word does not load the CLUT"
    );
    assert_eq!(field(preload, 61, 3), 2, "the preload word carries CLD 2");
    assert_eq!(field(preload, 20, 6), 0x13, "the preload word is PSMT8H");
    let pages = LivePageTable::read(&image)?
        .ok_or_else(|| other("gpCPrimitiveGroup is null in savestate 5"))?;
    assert_eq!(
        field(preload, 37, 14),
        u64::from(pages.clut_base) + u64::from(binding.clut_block),
        "CBP = [group+0xFC] + (selector & 0xF0) >> 2"
    );
    Ok(())
}

/// The plate is composited from the console's own resident page, and its
/// rectangle is the console's own `XYZ2` words.
#[test]
fn the_name_plate_composites_and_places_on_the_consoles_own_words() -> io::Result<()> {
    let Some(memory) = state_five()? else {
        return Ok(());
    };
    let image = EeMemory::new(&memory)?;
    let Some(sprite) = state_five_plate(&image)? else {
        return Err(other("savestate 5 has no live name plate"));
    };
    assert_eq!(sprite.depth, 97, "SetPriority(97), 0x0031B044");
    assert_eq!(sprite.masked_word, NAME_PLATE_ATTRIBUTE);
    assert_eq!(sprite.source_uv, NAME_PLATE_SOURCE_UV);
    assert_eq!(sprite.size, [256, NAME_PLATE_HEIGHT]);
    let composed = compose_name_plate(&image, &sprite, 0)?;
    let item = composed
        .item
        .ok_or_else(|| other(format!("no plate quad: {:?}", composed.notes)))?;
    assert_eq!(composed.slot, NAME_PLATE_TEXTURE_SLOT);
    assert_eq!(composed.images.len(), 1);
    assert_eq!(item.priority, overlay::priority::NAME_PLATE);
    assert_eq!(item.blend, lycoris_render::blend::BlendMode::Alpha);
    assert_eq!(item.scale, overlay::ColourScale::Modulate128);
    // The plate's own plane rectangle: position (-300, 118), origin (0, 0),
    // size (256, 30) at scale 1.
    assert_eq!(item.rect, [-300.0, 118.0, 256.0, 30.0]);
    // Gouraud, but on one plane: RGB is constant and alpha ramps in x.
    assert!(!item.flat());
    assert!(item.planar_gouraud());
    assert!(item.oracle_ready());
    assert_eq!(
        item.corners,
        [0x7880_8080, 0x1880_8080, 0x7880_8080, 0x1880_8080]
    );
    assert_eq!(ramp_axis(&item.corners), "horizontally (left to right)");
    // The UV window is the sprite's own, in whole texels of a 512x256 page.
    let atlas = composed
        .images
        .first()
        .ok_or_else(|| other("no page image"))?;
    assert_eq!(atlas.dimensions, [512, 256]);
    let texture = item
        .texture
        .ok_or_else(|| other("the plate is untextured"))?;
    assert_eq!(atlas.key, texture.key);
    assert_eq!(
        texture.uv,
        [0.0, 193.0 / 256.0, 256.0 / 512.0, 223.0 / 256.0]
    );
    // And the placement against the console's own primitive.
    let placement = placement()?;
    let (prim, worst) =
        name_plate_placement_check(&image, &sprite, &item, &placement, [28160, 29440])?
            .ok_or_else(|| other("the plate has no live primitive"))?;
    assert_eq!(
        prim, SPRITE_PRIM_TEXTURED_BLENDED,
        "triangle strip, IIP, TME, FST, ABE, CTXT 2"
    );
    assert_eq!(
        worst, 0.0,
        "Placement::plane_rect reproduces the XYZ2 words"
    );
    Ok(())
}

/// The whole live composition on savestate 5: the two glyph runs, the
/// cursor and the plate, with every placement measured against the
/// console's own primitives.
///
/// This is the check `console-compare.md` reports per wave, run without a
/// GPU: the dialogue line reads "Jack Russell!" with all thirteen drawn
/// tokens revealed, the name run reads "Adele", both place at 0.0000
/// draw-target pixels, and **every** item the frame produces is answerable
/// by `overlay::composite_pixel` — which is what keeps the integer oracle
/// at zero deviating pixels once the plate joins the list.
#[test]
fn the_live_frame_composes_every_producer_the_oracle_can_finish() -> io::Result<()> {
    let (Some(memory), Some(font)) = (state_five()?, usa_font()?) else {
        return Ok(());
    };
    let placement = placement()?;
    let out = compose(&memory, &font, &placement, [28160, 29440], 1)?;
    let dialogue = out
        .runs
        .iter()
        .find(|run| run.priority == overlay::priority::DIALOGUE_TEXT)
        .ok_or_else(|| other("no dialogue run"))?;
    assert_eq!(dialogue.text, "Jack Russell!");
    assert_eq!(
        (dialogue.revealed, dialogue.total),
        (13, 13),
        "the stream cursor is the page's own 0F 20 record, so the line is whole"
    );
    assert_eq!(
        dialogue.quads, 12,
        "the space spends budget and draws nothing"
    );
    assert_eq!(dialogue.placement_deviation, Some(0.0));
    assert_eq!(dialogue.live_origin, Some([-78, 190]));
    assert!(dialogue.missing.is_empty());
    let name = out
        .runs
        .iter()
        .find(|run| run.priority == NAME_TEXT_PRIORITY)
        .ok_or_else(|| other("no name run"))?;
    assert_eq!(name.text, "Adele");
    assert_eq!((name.revealed, name.total), (5, 5));
    assert_eq!(name.placement_deviation, Some(0.0));
    assert_eq!(name.origin, [-280, 156]);
    // The plate is composited, and the whole list is oracle-ready.
    let plate = out
        .items
        .iter()
        .find(|item| item.priority == overlay::priority::NAME_PLATE)
        .ok_or_else(|| other("the name plate is not in the item list"))?;
    assert!(plate.planar_gouraud());
    assert!(
        out.items.iter().all(overlay::OverlayItem::oracle_ready),
        "every item can be finished by the CPU integer oracle"
    );
    // Submission order is the engine's: 97, 95, 50, 50.
    let order: Vec<u16> = out.items.iter().map(|item| item.priority).collect();
    assert_eq!(order.first(), Some(&overlay::priority::NAME_PLATE));
    assert!(order.windows(2).all(|pair| pair[0] >= pair[1]));
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code == "overlay.name-plate-background-composited"),
        "{:?}",
        out.diagnostics.iter().map(|d| &d.code).collect::<Vec<_>>()
    );
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code == "overlay.talk-cursor-composited")
    );
    // No savestate holds a bust-up, so the portrait is absent by name.
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code == "overlay.portrait-absent"),
        "{:?}",
        out.diagnostics.iter().map(|d| &d.code).collect::<Vec<_>>()
    );
    Ok(())
}

/// The plate's own alpha ramp, evaluated through the oracle: the left edge
/// is near `0x78` and the right near `0x18`, and the value depends on x
/// alone because the corners lie on one plane.
#[test]
fn the_plate_ramp_is_a_function_of_x_alone() -> io::Result<()> {
    let corners = [0x7880_8080u32, 0x1880_8080, 0x7880_8080, 0x1880_8080];
    assert!(overlay::corners_planar(corners));
    let rect = overlay::PixelRect {
        x0: 18.0,
        y0: 310.25,
        x1: 248.375,
        y1: 336.25,
    };
    let alpha = |x: u32, y: u32| {
        overlay::corner_channels(overlay::interpolated_corner(corners, &rect, [x, y]))[3]
    };
    assert_eq!(alpha(18, 311), alpha(18, 330), "no dependence on y");
    assert_eq!(alpha(248, 311), alpha(248, 335));
    assert!(alpha(18, 311) >= 0x77 && alpha(18, 311) <= 0x78);
    assert!(alpha(247, 311) >= 0x18 && alpha(247, 311) <= 0x19);
    // Monotone across the plate, never leaving the authored range.
    let mut previous = 0xFFu8;
    for x in 18..248 {
        let value = alpha(x, 320);
        assert!(value <= previous, "alpha rises at x {x}");
        assert!((0x18..=0x78).contains(&value));
        previous = value;
    }
    Ok(())
}

pub(super) fn game_source_path() -> Option<std::path::PathBuf> {
    let path = std::env::var_os("LYCORIS_GAME_SOURCE")
        .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
        .or_else(|| std::env::var_os("LYCORIS_USA_ISO"))
        .map(std::path::PathBuf::from);
    if path.is_none() {
        eprintln!("skipped: set LYCORIS_GAME_SOURCE, LYCORIS_GAME_PATH or LYCORIS_USA_ISO");
    }
    path
}

pub(super) fn usa_font() -> io::Result<Option<Font>> {
    let Some(path) = game_source_path() else {
        return Ok(None);
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let build = lycoris_formats::build::identify(source.as_ref())?.build;
    lycoris_formats::font::Font::load(
        source.as_ref(),
        build,
        &lycoris_formats::font::Limits::default(),
    )
    .map(Some)
}

#[test]
fn the_two_clut_banks_are_two_atlases_and_bank_one_is_unchanged() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let slot = GlyphSlot {
        source: 0,
        page: font::DIALOGUE_FONT_PAGE,
        half: 0,
        index: 0x20,
    };
    let build = |bank: usize| {
        build_atlases(
            &font,
            None,
            &[BankedSlot { slot, bank }],
            ATLAS_FIRST_KEY,
            None,
        )
    };
    let (dialogue_set, dialogue_images) = build(font::DIALOGUE_BANK)?;
    let (box_set, box_images) = build(font::MESSAGE_BOX_BANK)?;
    assert_eq!(dialogue_set.pages().len(), 1);
    assert_eq!(box_set.pages().len(), 1);
    let dialogue_page = dialogue_set
        .pages()
        .first()
        .ok_or_else(|| other("no atlas"))?;
    let box_page = box_set.pages().first().ok_or_else(|| other("no atlas"))?;
    assert_eq!(dialogue_page.bank, font::DIALOGUE_BANK);
    assert_eq!(box_page.bank, font::MESSAGE_BOX_BANK);

    // (1) The bank-1 atlas is the call this path has always made.
    let tiles = font
        .page(font::DIALOGUE_FONT_PAGE, 0)
        .ok_or_else(|| other("no page 1 half 0"))?;
    let clut = font.clut().ok_or_else(|| other("no CLUT"))?;
    let reference = overlay::font_page_atlas(
        tiles,
        clut,
        font::DIALOGUE_BANK,
        slot.index,
        1,
        ATLAS_COLUMNS,
        dialogue_page.key,
    )?;
    let built = dialogue_images.first().ok_or_else(|| other("no image"))?;
    assert_eq!(built.key, reference.key);
    assert_eq!(built.dimensions, reference.dimensions);
    assert_eq!(built.pixels, reference.pixels);
    assert_eq!(bank_tag(font::DIALOGUE_BANK), 0);

    // (2) Bank 2 is a different image under a different revision.
    let boxed = box_images.first().ok_or_else(|| other("no image"))?;
    assert_ne!(boxed.key.revision, dialogue_page.key.revision);
    assert_ne!(boxed.pixels, built.pixels);

    // (3) Both at once: two atlases, each slot resolving to its own.
    let (both, images) = build_atlases(
        &font,
        None,
        &[
            BankedSlot {
                slot,
                bank: font::DIALOGUE_BANK,
            },
            BankedSlot {
                slot,
                bank: font::MESSAGE_BOX_BANK,
            },
        ],
        ATLAS_FIRST_KEY,
        None,
    )?;
    assert_eq!(both.pages().len(), 2);
    assert_eq!(images.len(), 2);
    let found = |bank: usize| both.find_in_bank(slot, bank).map(|atlas| atlas.key);
    assert_eq!(found(font::DIALOGUE_BANK), Some(dialogue_page.key));
    assert_ne!(found(font::MESSAGE_BOX_BANK), found(font::DIALOGUE_BANK));
    assert_eq!(found(font::CLUT_BANKS), None);
    // The default lookup is still the dialogue's.
    assert_eq!(
        both.find(slot).map(|atlas| atlas.key),
        found(font::DIALOGUE_BANK)
    );
    Ok(())
}

#[test]
fn actual_usa_shared_outline_chunks_preserve_cells_and_complete_identity() -> io::Result<()> {
    use lycoris_render::font_glyphs::{CellFormat, GlyphFont, TektonCut};
    use std::{
        path::Path,
        sync::{Arc, Mutex},
    };
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let Some(path) = std::env::var_os("LYCORIS_TEST_TEKTON_FONT") else {
        return Ok(());
    };
    let cut = Path::new(&path)
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(TektonCut::from_file_name);
    let glyphs = Mutex::new(GlyphFont::load(Path::new(&path), cut)?);
    let raster = GlyphRaster {
        font: &glyphs,
        cell_scale: [2, 4],
        format: CellFormat::SignedDistance,
    };
    let tiles = font
        .page(font::DIALOGUE_FONT_PAGE, 0)
        .expect("USA dialogue page");
    let mut indices: Vec<_> = (0..tiles.tile_count())
        .step_by((tiles.tile_count() / 7).max(1))
        .collect();
    indices.push(0x006a - 0x10);
    indices.sort_unstable();
    indices.dedup();
    let slots: Vec<_> = [font::DIALOGUE_BANK, font::MESSAGE_BOX_BANK]
        .into_iter()
        .flat_map(|bank| {
            indices.iter().copied().map(move |index| BankedSlot {
                bank,
                slot: GlyphSlot {
                    source: 0,
                    page: font::DIALOGUE_FONT_PAGE,
                    half: 0,
                    index,
                },
            })
        })
        .collect();
    let old = build_spanning_atlases(&font, None, &slots, ATLAS_FIRST_KEY, Some(&raster))?;
    let shared = build_atlases(&font, None, &slots, ATLAS_FIRST_KEY, Some(&raster))?;
    let repeated = build_atlases(&font, None, &slots, 0xC51A_0900_0000_0000, Some(&raster))?;
    assert_eq!(
        shared, repeated,
        "caller ownership cannot duplicate shared glyph pixels"
    );
    for (first, second) in shared.1.iter().zip(&repeated.1) {
        assert!(Arc::ptr_eq(&first.pixels, &second.pixels));
    }
    let cell = |set: &AtlasSet, images: &[OverlayImage], banked: BankedSlot| {
        let atlas = set
            .find_in_bank(banked.slot, banked.bank)
            .expect("requested glyph resolves");
        let image = images
            .iter()
            .find(|image| image.key == atlas.key)
            .expect("published atlas");
        let index = banked.slot.index - atlas.first;
        let width = image.dimensions[0] as usize / atlas.columns as usize;
        let height = image.dimensions[1] as usize / atlas.rows as usize;
        let x = index % atlas.columns as usize * width;
        let y = index / atlas.columns as usize * height;
        let pixels: Vec<_> = (y..y + height)
            .flat_map(|row| {
                image.pixels[row * image.dimensions[0] as usize + x
                    ..row * image.dimensions[0] as usize + x + width]
                    .iter()
                    .copied()
            })
            .collect();
        (
            pixels,
            image
                .sdf
                .as_ref()
                .map(|sdf| (sdf.palette, sdf.field[index])),
        )
    };
    for banked in &slots {
        assert_eq!(
            cell(&old.0, &old.1, *banked),
            cell(&shared.0, &shared.1, *banked),
            "used cell or SDF sampling metadata changed: {banked:?}"
        );
    }
    let bytes = |images: &[OverlayImage]| {
        images
            .iter()
            .map(|image| image.pixels.len() * 4)
            .sum::<usize>()
    };
    assert!(
        bytes(&shared.1) < bytes(&old.1),
        "sparse source runs should not upload intervening glyphs"
    );
    let recoloured = font.clone().with_clut(
        font::Clut::from_words([0x8080_8080; font::CLUT_ENTRIES]),
        None,
    );
    let recoloured = build_atlases(&recoloured, None, &slots, 0, Some(&raster))?;
    assert_ne!(
        shared.0, recoloured.0,
        "CLUT content belongs to publication identity"
    );
    let scaled = GlyphRaster {
        cell_scale: [1, 2],
        ..raster
    };
    let scaled = build_atlases(&font, None, &slots, 0, Some(&scaled))?;
    assert_ne!(
        shared.0, scaled.0,
        "cell scale belongs to publication identity"
    );
    let colour = GlyphRaster {
        format: CellFormat::Colour,
        ..raster
    };
    let colour = build_atlases(&font, None, &slots, 0, Some(&colour))?;
    assert_ne!(
        shared.0, colour.0,
        "field format belongs to publication identity"
    );
    let other_fit = Mutex::new(GlyphFont::load(Path::new(&path), cut)?.without_per_glyph_fit());
    let other_fit = GlyphRaster {
        font: &other_fit,
        ..raster
    };
    let other_fit = build_atlases(&font, None, &slots, 0, Some(&other_fit))?;
    assert_ne!(
        shared.0, other_fit.0,
        "font fit belongs to publication identity"
    );
    let local_bytes = vec![0x11; 16 * font::TILE_BYTES];
    let local = font::TilePage::new(
        0,
        0,
        font::TileOrigin::MessageLocalBlock,
        &local_bytes,
        &font::Limits::default(),
    )?;
    let mut changed_bytes = local_bytes;
    changed_bytes[0] = 0x12;
    let changed_local = font::TilePage::new(
        0,
        0,
        font::TileOrigin::MessageLocalBlock,
        &changed_bytes,
        &font::Limits::default(),
    )?;
    let local_slots = [BankedSlot {
        bank: font::DIALOGUE_BANK,
        slot: GlyphSlot {
            source: 2,
            page: 0,
            half: 0,
            index: 0,
        },
    }];
    let local_a = build_atlases(&font, Some(&local), &local_slots, 0, Some(&raster))?;
    let local_b = build_atlases(&font, Some(&changed_local), &local_slots, 0, Some(&raster))?;
    assert_ne!(
        local_a.0, local_b.0,
        "RMF-local tile content belongs to publication identity"
    );
    assert_eq!(
        build_atlases(&font, None, &slots, ATLAS_FIRST_KEY, None)?,
        build_spanning_atlases(&font, None, &slots, ATLAS_FIRST_KEY, None)?,
        "native font publication changed"
    );
    Ok(())
}

/// A snapshot with a live window, built field by field: `MessageSnapshot`
/// has no `Default`, and every field here is one `MessageRuntime::snapshot`
/// publishes.
pub(super) fn published_snapshot(
    style: PageStyle,
    total: usize,
) -> lycoris_engine::message::MessageSnapshot {
    use lycoris_engine::message::{MessageSnapshot, NameWindow};
    MessageSnapshot {
        tick: 7,
        file_slot: 2,
        packet: 3,
        text_slot: 2,
        page: Some(0),
        revealed: 3,
        total,
        signal: 0,
        wait_remaining: 60.0,
        wait_flags: 1,
        skip_lock: 0,
        waiting: true,
        cursor: Some(23.0),
        speaker: None,
        style,
        portraits: Vec::new(),
        camera_side: Vec::new(),
        name_window: Some(NameWindow {
            mode: 1,
            window: 6,
            y: 118,
            message: 0,
            speaker: Some(0),
            name: None,
        }),
        box_extent: [0, 0],
        ended: false,
        obi: lycoris_engine::message::ObiState::default(),
        windows: lycoris_engine::message::window::WindowsSnapshot::default(),
        balloon: Default::default(),
        balloon_options: Vec::new(),
        bustup: Default::default(),
    }
}

/// The published path lays the same two runs out of a `MessageSnapshot`,
/// with no savestate anywhere, and reports the producers whose texels live
/// in the console's VRAM.
#[test]
fn the_published_snapshot_lays_out_the_same_runs() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let stream: Vec<u8> = vec![
        0x04, 0x20, 0xb2, 0xff, 0xbe, 0x00, // 04 20 absolute (-78, 190)
        0x6c, 0x00, 0x7d, 0x00, 0x7f, 0x00, 0x87, 0x00,
    ];
    let tokens = walk_tokens(&stream, 0, MAX_TOKENS)?;
    let style = PageStyle {
        colour: 0x805F_696A,
        shadow: 0,
        dimensions: Dimensions::DIALOGUE_2005,
        speed: 0,
        font_page: 1,
    };
    let page = layout::layout_page(&tokens, style, [0, 0], &SpacingTable::new(&font));
    let snapshot = published_snapshot(style, page.drawn);
    // Five roster glyph ids; the plate lays them out the same way.
    let name = [0x006c_u16, 0x007d, 0x007f, 0x0087, 0x0090];
    let out = compose_published(
        &snapshot,
        Some(&page),
        &PublishedNamePlate {
            name: &name,
            simple_packet: None,
            local_tiles: None,
            mirrored: false,
            texture: None,
        },
        None,
        None,
        &font,
        ATLAS_FIRST_KEY,
        0,
        None,
    )?;
    assert_eq!(out.runs.len(), 2, "the dialogue line and the plate's name");
    let dialogue = out
        .runs
        .iter()
        .find(|run| run.priority == overlay::priority::DIALOGUE_TEXT)
        .ok_or_else(|| other("no dialogue run"))?;
    assert_eq!(dialogue.revealed, 3, "the snapshot's own revealed count");
    assert_eq!(dialogue.quads, 3, "only revealed glyphs become quads");
    let plate = out
        .runs
        .iter()
        .find(|run| run.priority == NAME_TEXT_PRIORITY)
        .ok_or_else(|| other("no name run"))?;

    assert_eq!(
        name_plate_rect(118, false),
        PlaneRect {
            x: NAME_PLATE_X,
            y: 118,
            width: NAME_PLATE_WIDTH,
            height: 30,
        }
    );
    assert_eq!(
        name_plate_rect(118, true).x,
        NAME_PLATE_X_MIRRORED - NAME_PLATE_WIDTH,
        "RefreshPrimPosition subtracts [this+0x18C] for a mirrored plate"
    );
    assert_eq!(plate.origin, [-280, 156]);
    assert_eq!(plate.quads, 5);
    // Items come back in the engine's own order and every one of them is
    // answerable by the integer oracle.
    assert_eq!(out.items.len(), 8);
    assert!(out.items.iter().all(overlay::OverlayItem::oracle_ready));
    let order: Vec<u16> = out.items.iter().map(|item| item.priority).collect();
    assert!(order.windows(2).all(|pair| pair[0] >= pair[1]));
    // The producers whose texels are console VRAM are named, not drawn.
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code == "overlay.name-plate-background-page-unresolved"),
        "{:?}",
        out.diagnostics
    );
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code == "overlay.talk-cursor-page-unresolved"),
        "{:?}",
        out.diagnostics
    );
    // With a page resolved, the plate's background is composited from the
    // same `Init` literals the savestate path reads.
    let texture = TextureRef {
        key: TextureKey {
            id: PAGE_FIRST_KEY,
            revision: 1,
        },
        uv: [0.0, 193.0 / 256.0, 256.0 / 512.0, 223.0 / 256.0],
    };
    let with_page = compose_published(
        &snapshot,
        Some(&page),
        &PublishedNamePlate {
            name: &name,
            simple_packet: None,
            local_tiles: None,
            mirrored: false,
            texture: Some(texture),
        },
        None,
        None,
        &font,
        ATLAS_FIRST_KEY,
        0,
        None,
    )?;
    let background = with_page.items.first().ok_or_else(|| other("no items"))?;
    assert_eq!(background.priority, overlay::priority::NAME_PLATE);
    assert_eq!(background.rect, [-300.0, 118.0, 256.0, 30.0]);
    // A snapshot with no window open contributes nothing at all.
    let mut closed = published_snapshot(style, page.drawn);
    closed.file_slot = -1;
    let empty = compose_published(
        &closed,
        None,
        &PublishedNamePlate::default(),
        None,
        None,
        &font,
        ATLAS_FIRST_KEY,
        0,
        None,
    )?;
    assert!(empty.items.is_empty());
    assert!(empty.runs.is_empty());
    Ok(())
}

fn one_glyph_simple_packet(word: u16) -> Vec<u8> {
    let mut packet = Vec::new();
    packet.extend_from_slice(&1u32.to_le_bytes());
    packet.extend_from_slice(&0u32.to_le_bytes());
    packet.extend_from_slice(&word.to_le_bytes());
    packet.extend_from_slice(&0u16.to_le_bytes());
    packet
}

#[test]
fn published_name_geometry_uses_the_source_build_for_every_name_mode() -> io::Result<()> {
    use lycoris_core::GameBuild;

    let mut font_file = Vec::from(*b"Kods");
    font_file.extend_from_slice(&11_u32.to_le_bytes());
    for slot in 0..11 {
        let offset = match slot {
            2 => 0_u32,
            10 => font::TILE_BYTES as u32,
            _ => u32::MAX,
        };
        font_file.extend_from_slice(&offset.to_le_bytes());
    }
    font_file.extend_from_slice(&[0x11; font::TILE_BYTES]);
    font_file.extend_from_slice(&0x4881_u16.to_le_bytes());
    let raw = one_glyph_simple_packet(0x0010);

    for (build, width, height, top) in [
        (GameBuild::Usa, 22, 44, 112),
        (GameBuild::Japan, 28, 32, 116),
    ] {
        let font = Font::parse(&font_file, build, &font::Limits::default())?.with_clut(
            font::Clut::from_words([0x8080_8080; font::CLUT_ENTRIES]),
            None,
        );
        for (mode, count) in [(1, 1), (2, 1), (3, 1), (5, 3), (6, 3)] {
            for mirrored in [false, true] {
                let mut snapshot = published_snapshot(PageStyle::default(), 0);
                snapshot.page = None;
                snapshot.name_window = snapshot.name_window.map(|mut window| {
                    window.mode = mode;
                    window
                });
                let out = compose_published(
                    &snapshot,
                    None,
                    &PublishedNamePlate {
                        name: &[0x0010],
                        simple_packet: Some(&raw),
                        mirrored,
                        ..PublishedNamePlate::default()
                    },
                    None,
                    None,
                    &font,
                    ATLAS_FIRST_KEY,
                    0,
                    None,
                )?;
                let first_x = if mirrored { 280 - count * width } else { -280 };
                let run = out
                    .runs
                    .iter()
                    .find(|run| run.priority == NAME_TEXT_PRIORITY)
                    .ok_or_else(|| other("missing synthetic name run"))?;
                assert_eq!(run.origin, [first_x, top + height]);
                assert_eq!(run.quads, count as usize);
                let boxes: Vec<_> = out
                    .items
                    .iter()
                    .filter(|item| item.priority == NAME_TEXT_PRIORITY)
                    .map(|item| item.rect)
                    .collect();
                let expected: Vec<_> = (0..count)
                    .map(|index| {
                        [
                            f64::from(first_x + index * width),
                            f64::from(top),
                            f64::from(width),
                            f64::from(height),
                        ]
                    })
                    .collect();
                assert_eq!(boxes, expected, "{build:?}, mode {mode}, mirror {mirrored}");
            }
        }
    }
    Ok(())
}

#[test]
fn rmf_name_modes_draw_text_and_plate_with_the_file_local_tile() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let raw = one_glyph_simple_packet(0x8010);
    let local_bytes = vec![0x11; lycoris_formats::font::TILE_BYTES];
    let local = lycoris_formats::font::TilePage::new(
        0,
        0,
        lycoris_formats::font::TileOrigin::MessageLocalBlock,
        &local_bytes,
        &lycoris_formats::font::Limits::default(),
    )?;
    let texture = TextureRef {
        key: TextureKey {
            id: PAGE_FIRST_KEY,
            revision: 7,
        },
        uv: [0.0, 0.0, 0.5, 0.125],
    };
    for mode in [2u16, 3] {
        let mut snapshot = published_snapshot(PageStyle::default(), 0);
        snapshot.page = None;
        snapshot.name_window = snapshot.name_window.map(|mut window| {
            window.mode = mode;
            window.message = 1;
            window
        });
        let out = compose_published(
            &snapshot,
            None,
            &PublishedNamePlate {
                name: &[],
                simple_packet: Some(&raw),
                local_tiles: Some(&local),
                mirrored: false,
                texture: Some(texture),
            },
            None,
            None,
            &font,
            ATLAS_FIRST_KEY,
            0,
            None,
        )?;
        let run = out
            .runs
            .iter()
            .find(|run| run.priority == NAME_TEXT_PRIORITY)
            .ok_or_else(|| other("RMF name produced no text run"))?;
        assert_eq!(run.quads, 1, "RmfStartSimple walks the whole packet");
        assert!(
            out.items
                .iter()
                .any(|item| { item.priority == overlay::priority::NAME_PLATE })
        );
        let glyph = out
            .items
            .iter()
            .find(|item| item.priority == NAME_TEXT_PRIORITY)
            .ok_or_else(|| other("RMF name produced no glyph item"))?;
        assert_eq!(glyph.corners, [NAME_TEXT_COLOUR; 4]);
        assert!(
            out.images.iter().any(|image| {
                glyph
                    .texture
                    .is_some_and(|binding| image.key == binding.key)
                    && image.pixels.iter().any(|pixel| pixel[3] != 0)
            }),
            "source-2 tile bytes become the uploaded name atlas"
        );
    }
    Ok(())
}

#[test]
fn anonymous_modes_replace_roster_and_rmf_text_with_three_question_marks() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let raw = one_glyph_simple_packet(0x006C);
    let authored_name = [0x006C, 0x007D, 0x007F, 0x0087, 0x0090];
    for mode in [5u16, 6] {
        let mut snapshot = published_snapshot(PageStyle::default(), 0);
        snapshot.page = None;
        snapshot.name_window = snapshot.name_window.map(|mut window| {
            window.mode = mode;
            window.message = 0;
            window
        });
        let out = compose_published(
            &snapshot,
            None,
            &PublishedNamePlate {
                name: &authored_name,
                simple_packet: Some(&raw),
                local_tiles: None,
                mirrored: false,
                texture: None,
            },
            None,
            None,
            &font,
            ATLAS_FIRST_KEY,
            0,
            None,
        )?;
        let run = out
            .runs
            .iter()
            .find(|run| run.priority == NAME_TEXT_PRIORITY)
            .ok_or_else(|| other("anonymous name produced no run"))?;
        assert_eq!(run.quads, 3);
        assert_eq!(run.text, "???");
        for glyph in out
            .items
            .iter()
            .filter(|item| item.priority == NAME_TEXT_PRIORITY)
        {
            assert_eq!(glyph.corners, [NAME_TEXT_COLOUR; 4]);
        }
        assert!(
            out.diagnostics
                .iter()
                .any(|entry| { entry.code == "overlay.name-text-shadow-not-composited" })
        );
    }
    Ok(())
}

#[test]
fn frame_out_and_field_window_requests_do_not_draw_a_character_plate() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let texture = TextureRef {
        key: TextureKey { id: 1, revision: 1 },
        uv: [0.0, 0.0, 1.0, 1.0],
    };
    let mut frame_out = published_snapshot(PageStyle::default(), 0);
    frame_out.page = None;
    frame_out.name_window = frame_out.name_window.map(|mut window| {
        window.mode = 0;
        window
    });
    let out = compose_published(
        &frame_out,
        None,
        &PublishedNamePlate {
            name: &[0x006C],
            simple_packet: None,
            local_tiles: None,
            mirrored: false,
            texture: Some(texture),
        },
        None,
        None,
        &font,
        ATLAS_FIRST_KEY,
        0,
        None,
    )?;
    assert!(out.items.is_empty());
    assert!(out.runs.is_empty());

    let mut field = frame_out;
    field.name_window = field.name_window.map(|mut window| {
        window.mode = 9;
        window.window = 5;
        window.y = i16::MIN;
        window
    });
    let out = compose_published(
        &field,
        None,
        &PublishedNamePlate {
            name: &[0x006C],
            simple_packet: None,
            local_tiles: None,
            mirrored: false,
            texture: Some(texture),
        },
        None,
        None,
        &font,
        ATLAS_FIRST_KEY,
        0,
        None,
    )?;
    assert!(out.items.is_empty());
    assert!(out.diagnostics.iter().any(|entry| {
        entry.code == "overlay.field-name-window-layout-unresolved"
            && entry.summary.contains("resolved -208")
    }));
    Ok(())
}

#[test]
fn a_standalone_message_box_does_not_draw_the_closed_dialogues_name_plate() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let style = PageStyle::default();
    let tokens = walk_tokens(&[0x6c, 0x00], 0, MAX_TOKENS)?;
    let box_page = lycoris_engine::message::layout::layout_page(
        &tokens,
        style,
        [0, 0],
        &SpacingTable::new(&font),
    );
    let mut snapshot = published_snapshot(style, 0);
    snapshot.file_slot = -1;
    snapshot.text_slot = -1;
    snapshot.page = None;
    snapshot.cursor = None;
    let mut box_window = lycoris_engine::message::window::MessageBoxWindow::default();
    let _ = box_window.send(lycoris_engine::message::window::message::OPEN);
    let mut sounds = Vec::new();
    let _ = box_window.run(1.0, None, &mut sounds);
    snapshot.windows.message_box = Some(box_window.publish());
    snapshot.windows.message_box_text.push(box_page);

    let out = compose_published(
        &snapshot,
        None,
        &PublishedNamePlate {
            name: &[0x006c],
            simple_packet: None,
            local_tiles: None,
            mirrored: false,
            texture: Some(TextureRef {
                key: TextureKey { id: 1, revision: 1 },
                uv: [0.0, 0.0, 1.0, 1.0],
            }),
        },
        None,
        None,
        &font,
        ATLAS_FIRST_KEY,
        0,
        None,
    )?;
    assert!(out.runs.iter().any(|run| run.source == "message box text"));
    assert!(
        out.runs
            .iter()
            .all(|run| run.priority != NAME_TEXT_PRIORITY)
    );
    assert!(
        out.items
            .iter()
            .all(|item| item.priority != overlay::priority::NAME_PLATE)
    );
    Ok(())
}
