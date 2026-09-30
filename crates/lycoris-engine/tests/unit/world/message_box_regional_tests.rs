use super::*;
use crate::message::{AttachMode, MessageAsset, WindowParam, layout::glyph_box, window};

struct Assets(MessageAsset);
impl EventAssets for Assets {
    fn message_asset(
        &mut self,
        _mode: AttachMode,
        _file: i32,
        _script: u32,
        _map: Option<u32>,
        _character: (u16, u16),
        _packet: u16,
    ) -> io::Result<Option<MessageAsset>> {
        Ok(Some(self.0.clone()))
    }
}

#[test]
fn message_box_attachment_preserves_glyphs_and_applies_regional_geometry() -> io::Result<()> {
    let mut packet = Vec::new();
    packet.extend_from_slice(&1_u32.to_le_bytes());
    packet.extend_from_slice(&0_u32.to_le_bytes());
    packet.extend_from_slice(&0x8010_u16.to_le_bytes());
    packet.extend_from_slice(&0_u16.to_le_bytes());
    let local = Arc::new(lycoris_formats::font::TilePage::new(
        0,
        0,
        lycoris_formats::font::TileOrigin::MessageLocalBlock,
        &[0x11; lycoris_formats::font::TILE_BYTES],
        &lycoris_formats::font::Limits::default(),
    )?);
    let mut asset = MessageAsset::packet_only(Arc::from(packet));
    asset.local_tiles = Some(local.clone());
    let mut assets = Assets(asset);
    for (build, expected_size, baseline_offset) in [
        (GameBuild::Usa, [22, 44], -4),
        (GameBuild::Japan, [26, 26], 0),
    ] {
        let mut world = World::new(build, PlaybackPolicy::default());
        let param = window::MessageBoxParam {
            kind: window::box_kind::CHOICE,
            message_data: 2,
            field_08: 0,
            ..window::MessageBoxParam::defaults()
        };
        assert!(world.messages.windows.send(
            0,
            9,
            window::message::START,
            Some(&WindowParam::MessageBox(param))
        ));
        world.attach_message_box_text(
            &mut assets,
            RequestOrigin {
                tick: 0,
                slot: 0,
                mode: 0,
                script: 0,
            },
            &param,
        )?;
        let published = world.messages.windows.publish();
        let local_tiles = published
            .message_box_local_tiles
            .ok_or_else(|| io::Error::other("message box lost its local glyph block"))?;
        assert!(Arc::ptr_eq(&local, &local_tiles));
        assert_eq!(published.message_box_text.len(), 2);
        let geometry = published
            .message_box
            .ok_or_else(|| io::Error::other("missing message box"))?
            .layout;
        for (page, origin) in published
            .message_box_text
            .iter()
            .zip([geometry.text_origin, geometry.option_origin])
        {
            let glyph = page
                .lines
                .iter()
                .flat_map(|line| &line.glyphs)
                .next()
                .ok_or_else(|| io::Error::other("message box lost its glyph"))?;
            assert_eq!(glyph_box(glyph.dimensions), expected_size, "{build:?}");
            assert_eq!(glyph.y, origin[1] + baseline_offset, "{build:?}");
        }
    }
    Ok(())
}

#[test]
fn choice_attachment_keeps_japanese_rows_and_their_selection_geometry() -> io::Result<()> {
    let mut packet = Vec::new();
    packet.extend_from_slice(&3_u32.to_le_bytes());
    packet.extend_from_slice(&0_u32.to_le_bytes());
    for row in 0..3 {
        if row != 0 {
            packet.extend_from_slice(&[0x0A, 0]);
        }
        packet.extend_from_slice(&0x0010_u16.to_le_bytes());
    }
    packet.extend_from_slice(&0_u16.to_le_bytes());
    let mut assets = Assets(MessageAsset::packet_only(Arc::from(packet)));
    for (build, pitch, total_height, lift) in [
        (GameBuild::Japan, 26, 168, 0),
        (GameBuild::Usa, 28, 188, 14),
    ] {
        let mut world = World::new(build, PlaybackPolicy::default());
        let param = window::MessageBoxParam {
            kind: window::box_kind::CHOICE,
            message_data: 2,
            field_08: 0,
            cursor: 2,
            ..window::MessageBoxParam::defaults()
        };
        assert!(world.messages.windows.send(
            0,
            window::MESSAGE_BOX_ID,
            window::message::START,
            Some(&WindowParam::MessageBox(param)),
        ));
        world.attach_message_box_text(
            &mut assets,
            RequestOrigin {
                tick: 0,
                slot: 0,
                mode: 0,
                script: 0,
            },
            &param,
        )?;
        let published = world.messages.windows.publish();
        let box_window = published.message_box.expect("attached message box");
        assert_eq!(box_window.rows, 3, "{build:?}");
        assert_eq!(box_window.layout.text_height, total_height, "{build:?}");
        for page in &published.message_box_text {
            assert_eq!(page.lines.len(), 3);
            for pair in page.lines.windows(2) {
                assert_eq!(
                    pair[1].glyphs[0].y - pair[0].glyphs[0].y,
                    pitch,
                    "{build:?}"
                );
            }
        }
        assert_eq!(
            box_window.layout.decoration_origin[1],
            box_window.layout.option_origin[1] - window::BOX_DECORATION_SIZE[1] / 2 - lift
                + 2 * pitch,
            "{build:?}"
        );
    }
    Ok(())
}

#[test]
fn japanese_choice_ruby_keeps_the_first_emitted_sprite_height() -> io::Result<()> {
    let mut packet = Vec::new();
    packet.extend_from_slice(&4_u32.to_le_bytes());
    packet.extend_from_slice(&0_u32.to_le_bytes());
    // Base glyph, half-sized ruby, restored base glyph and a second base row.
    // The ruby line is flushed into LaidPage before the surrounding base line.
    for word in [
        0x0010_u16, 0x1009, 0x0030, 0x2003, 0x0680, 0x0680, 0x0011, 0x1109, 0x0030, 0x0012, 0x000A,
        0x0013, 0,
    ] {
        packet.extend_from_slice(&word.to_le_bytes());
    }
    let mut assets = Assets(MessageAsset::packet_only(Arc::from(packet)));
    let mut world = World::new(GameBuild::Japan, PlaybackPolicy::default());
    let param = window::MessageBoxParam {
        kind: window::box_kind::CHOICE,
        message_data: 2,
        field_08: 0,
        cursor: 1,
        ..window::MessageBoxParam::defaults()
    };
    assert!(world.messages.windows.send(
        0,
        window::MESSAGE_BOX_ID,
        window::message::START,
        Some(&WindowParam::MessageBox(param)),
    ));
    world.attach_message_box_text(
        &mut assets,
        RequestOrigin {
            tick: 0,
            slot: 0,
            mode: 0,
            script: 0,
        },
        &param,
    )?;
    let published = world.messages.windows.publish();
    let options = &published.message_box_text[1];
    assert!(
        options.lines[0].ruby,
        "exercise the non-draw-order line storage"
    );
    assert_eq!(glyph_box(options.lines[0].dimensions), [13, 13]);
    assert_eq!(window::box_first_sprite_height(options), 26);
    let box_window = published.message_box.expect("attached message box");
    assert_eq!(box_window.rows, 2, "ruby must not double selectable rows");
    assert_eq!(
        box_window.layout.decoration_origin[1],
        box_window.layout.option_origin[1] - 22 + 26
    );
    Ok(())
}
