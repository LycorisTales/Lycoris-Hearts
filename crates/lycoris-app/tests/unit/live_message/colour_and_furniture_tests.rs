use super::{tests::usa_font, *};
use lycoris_engine::message::layout;
use lycoris_render::overlay::TextureRef;

/// The USA release, opened the way `OverlayAssets::load_with_font` opens it.
fn usa_source() -> io::Result<
    Option<(
        Box<dyn lycoris_formats::source::AssetSource>,
        lycoris_core::GameBuild,
    )>,
> {
    let Some(path) = super::tests::game_source_path() else {
        return Ok(None);
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let build = lycoris_formats::build::identify(source.as_ref())?.build;
    Ok(Some((source, build)))
}

/// Every extracted software-renderer savestate's `eeMemory.bin`, by name.
fn every_savestate() -> io::Result<Vec<(String, Vec<u8>)>> {
    let Some(root) = std::env::var_os("LYCORIS_APP_REFERENCES") else {
        eprintln!("skipped: set LYCORIS_APP_REFERENCES for message capture comparisons");
        return Ok(Vec::new());
    };
    let directory = std::path::PathBuf::from(root).join("messages/states");
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&directory)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let bytes = std::fs::read(entry.path().join("eeMemory.bin"))?;
        out.push((entry.file_name().to_string_lossy().into_owned(), bytes));
    }
    if out.is_empty() {
        return Err(io::Error::other(
            "messages/states must contain at least one memory capture",
        ));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

fn state_five() -> io::Result<Option<Vec<u8>>> {
    super::tests::state_five()
}

#[test]
fn the_name_colour_is_the_windows_own_literal_not_the_dialogues() -> io::Result<()> {
    // The chain's arithmetic, as `Init` performs it.
    assert_eq!(
        NAME_TEXT_COLOUR & 0x00FF_FFFF,
        0x0021_5A80,
        "Init masks the top byte off: dsll32 8 / dsrl32 8 at 0x0031AFC0"
    );
    assert_eq!(
        NAME_TEXT_COLOUR >> 24,
        0x80,
        "Process's ramp saturates at 128"
    );
    let Some(memory) = state_five()? else {
        return Ok(());
    };
    let image = EeMemory::new(&memory)?;
    let state = LiveMessageState::read(&image, &live::LiveLimits::default())?;
    let window = state
        .name_windows
        .iter()
        .find(|window| window.helper != 0)
        .ok_or_else(|| other("savestate 5 has no drawing name window"))?;
    assert_eq!(
        window.colour,
        NAME_TEXT_COLOUR & 0x00FF_FFFF,
        "name window primitive+0x190"
    );
    for sprite in &window.sprites {
        assert_eq!(
            sprite.rgbaq, NAME_TEXT_COLOUR,
            "every live name glyph carries Show's literal with process's saturated alpha"
        );
    }
    // The two `_MES_DATA`s the window and the dialogue own, and their
    // shadow gates.
    let name_slot = state
        .slots
        .iter()
        .find(|slot| slot.priority == u32::from(NAME_TEXT_PRIORITY) && slot.sprite_count > 0)
        .ok_or_else(|| other("savestate 5 has no live name message state"))?;
    assert_eq!(name_slot.colour, NAME_TEXT_COLOUR & 0x00FF_FFFF);
    assert_eq!(
        name_slot.shadow, NAME_TEXT_SHADOW,
        "_SetText writes mes+0x04 = 0x00010101 (0x0031A8D8/0x0031A930)"
    );
    let dialogue_slot = state
        .slots
        .iter()
        .find(|slot| {
            slot.priority == u32::from(overlay::priority::DIALOGUE_TEXT) && slot.sprite_count > 0
        })
        .ok_or_else(|| other("savestate 5 has no live dialogue message state"))?;
    assert_eq!(
        dialogue_slot.shadow, 0,
        "every shipped dialogue page authors a zero shadow, so put text's shadow pass (gated) never runs for it"
    );
    assert_ne!(
        dialogue_slot.colour, name_slot.colour,
        "the two runs never shared a colour; taking the dialogue's for the plate was the defect"
    );
    for sprite in &dialogue_slot.sprites {
        assert_eq!(sprite.rgbaq, dialogue_slot.colour, "PutText 0x002D5C04");
    }
    Ok(())
}

#[test]
fn the_plate_background_corners_are_the_consoles_own_packet() -> io::Result<()> {
    for corner in NAME_PLATE_CORNERS {
        assert_eq!(
            corner & 0x00FF_FFFF,
            0x0080_8080,
            "Init's four set color seeds; MODULATE 128 is the identity"
        );
    }
    assert_eq!(
        NAME_PLATE_CORNERS[0] >> 24,
        0x78,
        "+0x1B0 = 120, 0x0031AF8C"
    );
    assert_eq!(NAME_PLATE_CORNERS[1] >> 24, 0x18);
    assert_eq!(
        NAME_PLATE_CORNERS[0], NAME_PLATE_CORNERS[2],
        "the ramp is horizontal: TL == BL and TR == BR"
    );
    assert_eq!(NAME_PLATE_CORNERS[1], NAME_PLATE_CORNERS[3]);
    let Some(memory) = state_five()? else {
        return Ok(());
    };
    let image = EeMemory::new(&memory)?;
    let state = LiveMessageState::read(&image, &live::LiveLimits::default())?;
    let window = state
        .name_windows
        .iter()
        .find(|window| window.helper != 0)
        .ok_or_else(|| other("savestate 5 has no drawing name window"))?;
    let plate = LiveSpriteG::read(&image, window.address + NAME_PLATE_SPRITE_OFFSET)?;
    assert_eq!(
        plate.colours, NAME_PLATE_CORNERS,
        "the console's own four RGBAQ words for the appeared plate"
    );
    Ok(())
}

/// The published composition draws the name in the console's colour and the
/// plate in the console's ramp, whatever the dialogue's own style is.
#[test]
fn the_published_runs_take_the_right_colour_each() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let stream: Vec<u8> = vec![0x6c, 0x00, 0x7d, 0x00, 0x7f, 0x00];
    let tokens = walk_tokens(&stream, 0, MAX_TOKENS)?;
    let style = PageStyle {
        colour: 0x805F_696A,
        shadow: 0,
        dimensions: Dimensions::DIALOGUE_2005,
        speed: 0,
        font_page: 1,
    };
    let page = layout::layout_page(&tokens, style, [0, 0], &SpacingTable::new(&font));
    let mut snapshot = super::tests::published_snapshot(style, page.drawn);
    snapshot.revealed = page.drawn;
    let name = [0x006c_u16, 0x007d, 0x007f, 0x0087, 0x0090];
    let texture = TextureRef {
        key: TextureKey {
            id: PAGE_FIRST_KEY,
            revision: 1,
        },
        uv: [0.0, 193.0 / 256.0, 256.0 / 512.0, 223.0 / 256.0],
    };
    let out = compose_published(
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
    let plate = out
        .items
        .iter()
        .find(|item| item.priority == overlay::priority::NAME_PLATE)
        .ok_or_else(|| other("no plate background"))?;
    assert_eq!(plate.corners, NAME_PLATE_CORNERS);
    let names: Vec<_> = out
        .items
        .iter()
        .filter(|item| item.priority == NAME_TEXT_PRIORITY)
        .collect();
    assert_eq!(names.len(), 5);
    for item in names {
        assert_eq!(item.corners, [NAME_TEXT_COLOUR; 4]);
    }
    let lines: Vec<_> = out
        .items
        .iter()
        .filter(|item| item.priority == overlay::priority::DIALOGUE_TEXT)
        .collect();
    assert_eq!(lines.len(), 3);
    for item in lines {
        assert_eq!(
            item.corners, [style.colour; 4],
            "the dialogue line keeps its own message state+0x00"
        );
    }
    // The name run's shadow pass is stated, never silently dropped.
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code == "overlay.name-text-shadow-not-composited"),
        "{:?}",
        out.diagnostics
    );
    Ok(())
}

// ------------------------------------------------------- the talk cursor

#[test]
fn the_cursor_position_is_set_cursor_modes_literal_not_the_window() -> io::Result<()> {
    assert_eq!(
        CURSOR_SEQUENCE_OFFSET,
        [300, 220],
        "0x43960000 / 0x435C0000, ignoring both float arguments"
    );
    assert_eq!(
        [
            i32::from(CURSOR_SEQUENCE_OFFSET[0]),
            i32::from(CURSOR_SEQUENCE_OFFSET[1])
        ],
        text_layout::TALK_CURSOR_ORIGIN,
        "the transcribed constant and the disassembled literal are the same pair"
    );
    let Some(memory) = state_five()? else {
        return Ok(());
    };
    let image = EeMemory::new(&memory)?;
    let state = LiveMessageState::read(&image, &live::LiveLimits::default())?;
    let control = state
        .control
        .ok_or_else(|| other("savestate 5 has no talk primitive control"))?;
    assert_eq!(
        control.cursor_mode,
        live::LiveTalkControl::CURSOR_MODE_ADVANCE
    );
    assert_eq!(control.cursor_position, [300.0, 220.0]);
    // The config field the raise is gated on is 0 on this state, so
    // `TalkRuntime`'s `wait_flags & 1` alone is the whole gate.
    let config = image.u32_at(0x003B_2664)?;
    let byte = image.u8_at(config)?;
    assert_eq!(
        (byte >> 4) & 3,
        0,
        "the voice-mode field page wait tests is below 2, so the cursor is raised whatever dialogue runtime+0x2B holds"
    );
    Ok(())
}

#[test]
fn the_disc_cursor_sequence_reproduces_the_transcribed_bob() -> io::Result<()> {
    let Some((source, build)) = usa_source()? else {
        return Ok(());
    };
    let cursor = CursorPage::load(source.as_ref(), build)?;
    assert_eq!(
        cursor.sequence.duration, 30,
        "PAF slot 3 member 2's own duration"
    );
    assert_eq!(cursor.binding.psm, paf::PSMT4HH, "the tpage operand's PSM");
    assert_eq!(cursor.binding.csa, 0);
    assert_eq!(cursor.binding.tcc, 1);
    assert_eq!(cursor.binding.tfx, 0, "MODULATE");
    assert_eq!(cursor.page.dimensions(MAX_PAGE_BYTES)?, [512, 256]);
    // Every keyframe the transcription records, checked against the file.
    for (clock, offset) in text_layout::TALK_CURSOR_KEYFRAMES {
        let composed = cursor.compose(clock, 0)?;
        assert_eq!(composed.items.len(), 1, "{:?}", composed.notes);
        let item = &composed.items[0];
        assert_eq!(item.priority, overlay::priority::TALK_CURSOR);
        assert_eq!(item.corners, [text_layout::TALK_CURSOR_COLOUR; 4]);
        assert_eq!(
            item.rect,
            [
                f64::from(text_layout::TALK_CURSOR_ORIGIN[0] - text_layout::TALK_CURSOR_ANCHOR[0]),
                f64::from(
                    text_layout::TALK_CURSOR_ORIGIN[1] + offset
                        - text_layout::TALK_CURSOR_ANCHOR[1]
                ),
                f64::from(text_layout::TALK_CURSOR_SIZE[0]),
                f64::from(text_layout::TALK_CURSOR_SIZE[1]),
            ],
            "clock {clock} should bob {offset} plane units up"
        );
        assert_eq!(item.rect, {
            let rect = text_layout::talk_cursor_rect(clock);
            [
                f64::from(rect.x),
                f64::from(rect.y),
                f64::from(rect.width),
                f64::from(rect.height),
            ]
        });
        assert!(item.flat(), "the integer oracle can finish it");
    }

    let long = cursor.compose(30.0 * 97.0 + 23.0, 0)?;
    let short = cursor.compose(23.0, 0)?;
    assert_eq!(long.items[0].rect, short.items[0].rect);
    assert_eq!(
        short.items[0].rect,
        [288.0, 200.0, 24.0, 24.0],
        "savestate 5's own live primitive, at its own clock 23"
    );
    // The texels are the page the console samples: the tile's top-left is
    // transparent and its arrow is inked.
    let image = &short.images[0];
    assert_eq!(image.dimensions, [512, 256]);
    let at = |x: usize, y: usize| image.pixels[y * 512 + x];
    assert_eq!(at(472, 128)[3], 0);
    assert_ne!(at(490, 129)[3], 0);
    Ok(())
}

/// The supplied debug-door choice uses mode 1; compare the disc-backed
/// published drawing with its saved native primitive.
#[test]
fn the_selection_cursor_matches_the_debug_door_reference() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_SELECTION_STATE_EE") else {
        return Ok(());
    };
    let Some((source, build)) = usa_source()? else {
        return Err(other("selection reference check requires the USA source"));
    };
    let memory = std::fs::read(path)?;
    let image = EeMemory::new(&memory)?;
    let state = LiveMessageState::read(&image, &live::LiveLimits::default())?;
    let control = state.control.ok_or_else(|| other("no talk control"))?;
    assert_eq!(control.cursor_mode, 1);
    let slots = live::paf_slots(&image)?;
    let anims = live::prim_anims(&image, MAX_PRIM_ANIMS)?;
    let anim = anims
        .iter()
        .find(|anim| anim.id == control.cursor_slot)
        .ok_or_else(|| other("no selection cursor animation"))?;
    // The saved +0x40 still points at t=20 while +0x24 is already 20:
    // Seq::Run sampled t=19, then Base::Run advanced the clock.
    let mut sampled_anim = anim.clone();
    sampled_anim.clock = (anim.clock - anim.speed).max(0.0);
    let report = sequence_report(&image, &slots, &sampled_anim, "selection", "reference")?;
    assert_eq!(report.disagreements(), 0, "{}", report.summary());
    let cursor = CursorPage::load(source.as_ref(), build)?;
    let drawing = cursor.compose_selection(control.cursor_position, sampled_anim.clock, 0)?;
    assert_eq!(drawing.items.len(), report.primitives.len());
    assert!(!drawing.items.is_empty());
    for (item, native) in drawing.items.iter().zip(&report.primitives) {
        let native = LiveSpriteG::read(&image, native.address)?;
        let placed = lycoris_render::sprites::plane_sprite(
            native.position,
            native.origin,
            native.size,
            native.scale,
        );
        assert_eq!(
            item.rect,
            [
                f64::from(placed.rect.x),
                f64::from(placed.rect.y),
                f64::from(placed.rect.width),
                f64::from(placed.rect.height)
            ]
        );
        assert_eq!(item.priority, overlay::priority::TALK_CURSOR);
    }
    Ok(())
}

/// A published snapshot with the cursor raised draws it, on top of the
/// dialogue line the two share priority 50 with.
#[test]
fn the_published_cursor_lands_on_top_of_the_dialogue_line() -> io::Result<()> {
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let Some((source, build)) = usa_source()? else {
        return Ok(());
    };
    let cursor = CursorPage::load(source.as_ref(), build)?;
    let stream: Vec<u8> = vec![0x6c, 0x00, 0x7d, 0x00, 0x7f, 0x00];
    let tokens = walk_tokens(&stream, 0, MAX_TOKENS)?;
    let style = PageStyle {
        colour: 0x805F_696A,
        shadow: 0,
        dimensions: Dimensions::DIALOGUE_2005,
        speed: 0,
        font_page: 1,
    };
    let page = layout::layout_page(&tokens, style, [0, 0], &SpacingTable::new(&font));
    let mut snapshot = super::tests::published_snapshot(style, page.drawn);
    snapshot.revealed = page.drawn;
    snapshot.name_window = None;
    let out = compose_published(
        &snapshot,
        Some(&page),
        &PublishedNamePlate::default(),
        Some(&cursor),
        None,
        &font,
        ATLAS_FIRST_KEY,
        0,
        None,
    )?;
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| d.code == "overlay.talk-cursor-page-unresolved"),
        "the cursor is drawn, so it is not named: {:?}",
        out.diagnostics
    );
    let fifty: Vec<_> = out
        .items
        .iter()
        .filter(|item| item.priority == overlay::priority::TALK_CURSOR)
        .collect();
    assert_eq!(fifty.len(), 4, "three revealed glyphs and the indicator");
    let last = fifty.last().ok_or_else(|| other("no priority-50 item"))?;
    assert_eq!(
        last.kind,
        overlay::OverlayKind::Quad,
        "cursor animation creates its helper after put text, so the indicator is emitted last and lands on top"
    );
    assert_eq!(last.rect, [288.0, 200.0, 24.0, 24.0]);
    // A window with no dwell raises no cursor at all.
    snapshot.cursor = None;
    let quiet = compose_published(
        &snapshot,
        Some(&page),
        &PublishedNamePlate::default(),
        Some(&cursor),
        None,
        &font,
        ATLAS_FIRST_KEY,
        0,
        None,
    )?;
    assert!(
        quiet
            .items
            .iter()
            .all(|item| item.kind == overlay::OverlayKind::Glyph),
        "no dwell, no indicator"
    );
    Ok(())
}

// ------------------------------------------- the balloon and the bust-up

#[test]
fn a_live_choice_draws_its_bubbles_and_decorations() -> io::Result<()> {
    use lycoris_engine::message::balloon;
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let Some((source, build)) = usa_source()? else {
        return Ok(());
    };
    let pages = BalloonPage::load(source.as_ref(), build)?;
    let count = 3u8;
    let frames = (0..count)
        .map(|index| {
            let anchor = balloon::balloon_position(count, index, 0, 0).unwrap_or([0, 0]);
            let mut sequence = lycoris_engine::message::paf::Sequence::new(
                lycoris_engine::message::paf::SLOT_TALK,
                lycoris_engine::message::paf::MEMBER_BALLOON_FRAME,
                balloon::SEED_ATTRIBUTE,
                u32::from(2 * index) + balloon::FRAME_Z_BASE,
            );
            sequence.set_offset(anchor);
            sequence.change_frame(balloon::OPTION_STAGGER_FRAMES * f32::from(index));
            sequence.colour = Some(if index == 0 {
                balloon::SELECTED_FRAME_COLOUR
            } else {
                balloon::UNSELECTED_FRAME_COLOUR
            });
            balloon::BalloonFrameSnapshot {
                depth: index,
                anchor,
                text_colour: balloon::UNSELECTED_TEXT_COLOUR,
                jitter: [0.0, 0.0],
                text: [0, 0],
                sequence: (&sequence).into(),
            }
        })
        .collect::<Vec<_>>();
    let decorations = (0..2u8)
        .map(|index| {
            let sequence = lycoris_engine::message::paf::Sequence::new(
                lycoris_engine::message::paf::SLOT_TALK,
                lycoris_engine::message::paf::MEMBER_BALLOON_DECORATION,
                balloon::SEED_ATTRIBUTE,
                balloon::DECORATION_Z_BASE + u32::from(index),
            );
            balloon::BalloonDecorationSnapshot {
                travel: 0.0,
                position: [0, 0],
                scale: balloon::DECORATION_SCALE_BASE,
                colour: 0x8080_8080,
                sequence: (&sequence).into(),
            }
        })
        .collect::<Vec<_>>();
    let style = PageStyle::default();
    let mut snapshot = super::tests::published_snapshot(style, 0);
    snapshot.balloon.live = Some(balloon::LiveBalloonSnapshot {
        kind: balloon::BalloonKind::Balloon,
        dispatch: 0x24,
        record_offset: 0,
        count,
        cancel_allowed: false,
        cursor: 0,
        timer: f32::MAX,
        elapsed: 0.0,
        open_clock: 0.0,
        waits_forever: true,
        accepting_input: true,
        mirror: 0,
        halfwords: 0,
        frame_refused: None,
        frames,
        decorations,
        points: Vec::new(),
        cursor_position: [0.0; 2],
        cursor_animation_elapsed: 0.0,
    });
    let out = compose_published(
        &snapshot,
        None,
        &PublishedNamePlate::default(),
        None,
        Some(&pages),
        &font,
        ATLAS_FIRST_KEY,
        0,
        None,
    )?;
    let bubbles = out
        .items
        .iter()
        .filter(|item| {
            (balloon::FRAME_Z_BASE..balloon::FRAME_Z_BASE + 8).contains(&u32::from(item.priority))
        })
        .count();
    let flyers = out
        .items
        .iter()
        .filter(|item| {
            (balloon::DECORATION_Z_BASE..balloon::DECORATION_Z_BASE + 2)
                .contains(&u32::from(item.priority))
        })
        .count();
    println!("{bubbles} bubble quad(s), {flyers} decoration quad(s)");
    assert_eq!(bubbles, usize::from(count), "one quad per option");
    assert_eq!(flyers, 2, "both decorations");
    assert!(
        out.items
            .iter()
            .filter(|item| u32::from(item.priority) >= balloon::FRAME_Z_BASE)
            .all(|item| item.texture.is_some()),
        "every balloon quad samples the 2-D page"
    );
    assert!(
        !out.images.is_empty(),
        "the page is uploaded with the quads"
    );
    Ok(())
}

/// The balloon rule, stated as a test: no savestate in this repository has
/// one live, and a published snapshot with no live choice draws nothing
/// and says nothing — the state is the gate, not a standing refusal.
#[test]
fn no_savestate_has_a_live_balloon_and_the_rule_is_reported() -> io::Result<()> {
    let mut seen = 0;
    for (name, memory) in every_savestate()? {
        let image = EeMemory::new(&memory)?;
        let state = LiveMessageState::read(&image, &live::LiveLimits::default())?;
        let Some(control) = state.control else {
            continue;
        };
        seen += 1;
        assert_eq!(
            control.balloon, 0,
            "{name}: talk primitive control+0x04 is create balloon's own helper"
        );
    }
    println!("checked {seen} savestate(s) for a live balloon");
    // And the published path says so once per run.
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let style = PageStyle::default();
    let snapshot = super::tests::published_snapshot(style, 0);
    let out = compose_published(
        &snapshot,
        None,
        &PublishedNamePlate::default(),
        None,
        None,
        &font,
        ATLAS_FIRST_KEY,
        0,
        None,
    )?;
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| d.code.starts_with("overlay.balloon")),
        "a snapshot with no live choice reports nothing about the balloon: {:?}",
        out.diagnostics
    );
    assert!(
        out.state
            .iter()
            .all(|line| !line.contains("Published choice")),
        "{:?}",
        out.state
    );
    Ok(())
}

#[test]
fn no_savestate_has_a_live_bustup_and_the_absence_is_named() -> io::Result<()> {
    let mut seen = 0;
    for (name, memory) in every_savestate()? {
        let image = EeMemory::new(&memory)?;
        let state = LiveMessageState::read(&image, &live::LiveLimits::default())?;
        let Some(bustup) = state.bustup else {
            continue;
        };
        seen += 1;
        assert_eq!(
            bustup.live(),
            0,
            "{name}: talk bustup total control+0x3C/+0x40 are Create's own two slots, and both are null"
        );
    }
    println!("checked {seen} savestate(s) for a live bust-up");
    let Some(font) = usa_font()? else {
        return Ok(());
    };
    let snapshot = super::tests::published_snapshot(PageStyle::default(), 0);
    assert!(snapshot.portraits.is_empty());
    let out = compose_published(
        &snapshot,
        None,
        &PublishedNamePlate::default(),
        None,
        None,
        &font,
        ATLAS_FIRST_KEY,
        0,
        None,
    )?;
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code == "overlay.portrait-absent"),
        "{:?}",
        out.diagnostics
    );
    Ok(())
}

#[test]
fn the_window_frame_archive_holds_the_three_members_run_asks_for() -> io::Result<()> {
    use lycoris_engine::message::window;
    let Some((source, _build)) = usa_source()? else {
        return Ok(());
    };
    let pages = WindowFramePage::load(source.as_ref())?;
    assert_eq!(WINDOW_FRAME_ARCHIVE, 6, "0x003B723C and 0x003C5EA4");
    assert_eq!(window::WINDOW_PAF_SLOT, 1, "0x003237A0");
    // Members 1, 2 and 3 are exactly the three `Run` reads, and the cursor
    // is the only animated one — six frames of alpha ramp.
    assert_eq!(pages.frame.duration, 1, "member 1 is a still frame");
    assert_eq!(pages.list.duration, 1, "member 2 is a still decoration");
    assert_eq!(pages.cursor.duration, 6, "member 3 is the blinking cursor");
    assert_eq!(pages.frame.primitive_count, 2);
    assert_eq!(pages.list.primitive_count, 2);
    assert_eq!(pages.cursor.primitive_count, 2);
    // The frame's own quads, through the same drawer the balloon uses.
    let snapshot = lycoris_engine::message::window::MessageBoxWindow::new(
        lycoris_engine::message::window::MessageBoxParam::defaults(),
    );
    let mut window = snapshot;
    window.send(lycoris_engine::message::window::message::OPEN);
    let mut se = Vec::new();
    for _ in 0..24 {
        window.run(1.0, None, &mut se);
    }
    let published = window.publish();
    assert!(published.drawable(), "stage {}", published.stage);
    let (mut items, mut images) = (Vec::new(), Vec::new());
    let drawn = draw_window_frame(&mut items, &mut images, &pages, &published)?;
    assert!(drawn > 0, "member 1 placed no quad");
    assert_eq!(items.len(), drawn);

    assert_eq!(images.len(), 2, "one 2-D page upload per palette");
    assert_ne!(
        pages.frame_bindings[0].psm, pages.frame_bindings[1].psm,
        "the body is PSMT4HH and the emblem PSMT4HL"
    );

    let layout = published.layout;
    assert_eq!(published.kind, window::box_kind::PLAIN);
    assert!(layout.emblem);
    assert_eq!(layout.emblem_u_shift, window::BOX_EMBLEM_SIZE[0]);

    assert_eq!(
        layout.frame,
        [
            window::BOX_EMBLEM_SIZE[0] + window::BOX_MARGIN,
            window::BOX_EMBLEM_SIZE[1] + window::BOX_MARGIN
        ]
    );
    assert!(
        items
            .iter()
            .all(|item| item.kind == overlay::OverlayKind::Quad),
        "the frame is screen-space quads"
    );
    Ok(())
}

#[test]
fn the_choice_decorations_two_primitives_take_two_palettes() -> io::Result<()> {
    use lycoris_engine::message::window;
    let Some((source, _build)) = usa_source()? else {
        return Ok(());
    };
    let pages = WindowFramePage::load(source.as_ref())?;
    assert_eq!(
        pages.list_bindings.len(),
        2,
        "member {} has the feather and the underline",
        window::WINDOW_LIST_MEMBER
    );
    let (feather, underline) = (pages.list_bindings[0], pages.list_bindings[1]);
    println!("feather {feather:?} underline {underline:?}");
    assert_eq!(feather.csa, 5, "the feather's selector 0x5");
    assert_eq!(underline.csa, 11, "the underline's selector 0xB");
    assert_ne!(
        feather, underline,
        "one upload cannot serve both, which is why draw_window_frame makes two"
    );
    assert_ne!(
        WindowFramePage::key(&feather),
        WindowFramePage::key(&underline),
        "and the two uploads are keyed apart"
    );
    Ok(())
}

#[test]
fn the_balloon_members_draw_from_the_disc() -> io::Result<()> {
    let Some((source, build)) = usa_source()? else {
        return Ok(());
    };
    let pages = BalloonPage::load(source.as_ref(), build)?;
    println!("{}", pages.summary);
    assert!(pages.frame.primitive_count > 0);
    assert!(pages.decoration.primitive_count > 0);

    let seed = lycoris_engine::message::balloon::SEED_ATTRIBUTE;
    let frame_rgba = pages.page.rgba(
        &pages.frame_binding,
        MAX_PAGE_BYTES,
        MAX_PAGE_TEXELS,
        MAX_PAGE_BYTES,
    )?;
    let frame_page = lycoris_render::paf_draw::PageRef {
        key: BalloonPage::key(&pages.frame_binding),
        dimensions: frame_rgba.dimensions,
    };
    let mut drawn = 0usize;
    for option in 0..4u8 {
        let Some(anchor) = lycoris_engine::message::balloon::balloon_position(4, option, 0, 0)
        else {
            continue;
        };
        let draw = lycoris_render::paf_draw::SequenceDraw {
            paf: &pages.frame,
            clock: 20.0 * f32::from(option),
            offset: anchor,
            seed,
            priority: lycoris_render::overlay::priority::TALK_BALLOON,
            colour: Some(lycoris_engine::message::balloon::SELECTED_FRAME_COLOUR),
            scale: None,
            translate: [0, 0],
        };
        let items = lycoris_render::paf_draw::sequence_items(&draw, Some(frame_page), 0)?;
        println!(
            "bubble {option} at clock {} anchor {anchor:?}: {} quad(s), {} hidden, {} empty",
            draw.clock,
            items.items.len(),
            items.hidden,
            items.empty
        );
        drawn += items.items.len();
        for item in &items.items {
            assert!(item.texture.is_some(), "every bubble quad samples the page");
        }
    }
    assert!(
        drawn > 0,
        "CreateBalloon's bubble draws no quad at any clock"
    );

    let decoration_rgba = pages.page.rgba(
        &pages.decoration_binding,
        MAX_PAGE_BYTES,
        MAX_PAGE_TEXELS,
        MAX_PAGE_BYTES,
    )?;
    let decoration_page = lycoris_render::paf_draw::PageRef {
        key: BalloonPage::key(&pages.decoration_binding),
        dimensions: decoration_rgba.dimensions,
    };
    let mut decorations = 0usize;
    for (index, clock) in [0.0f32, 10.0].into_iter().enumerate() {
        let draw = lycoris_render::paf_draw::SequenceDraw {
            paf: &pages.decoration,
            clock,
            offset: [0, 0],
            seed,
            priority: u16::try_from(
                lycoris_engine::message::balloon::DECORATION_Z_BASE + index as u32,
            )
            .unwrap_or(u16::MAX),
            colour: Some(0x8080_8080),
            scale: Some(lycoris_engine::message::balloon::DECORATION_SCALE_BASE),
            translate: [0, 0],
        };
        let items = lycoris_render::paf_draw::sequence_items(&draw, Some(decoration_page), 0)?;
        println!(
            "decoration {index} at clock {clock}: {} quad(s)",
            items.items.len()
        );
        decorations += items.items.len();
    }
    assert!(
        decorations > 0,
        "CreateBalloon's decoration draws no quad at either clock"
    );
    Ok(())
}
