use lycoris_engine::message::{
    Dimensions, FixedPitch, MessagePacket, PadInput, PageStyle, TalkConfig, TalkRuntime,
};
use std::io;

const BODY: PageStyle = PageStyle {
    colour: 0x1122_3344,
    shadow: 0x5566_7788,
    dimensions: Dimensions {
        width: 0x1000,
        height: 0x1400,
    },
    speed: 0x0700,
    font_page: 1,
};
const ANNOTATION: PageStyle = PageStyle {
    colour: 0x8877_6655,
    shadow: 0x4433_2211,
    dimensions: Dimensions {
        width: 0x0800,
        height: 0x0C00,
    },
    speed: 0x0200,
    font_page: 2,
};

fn half_record(opcode: u8, subcode: u8, value: u16) -> Vec<u8> {
    let mut bytes = vec![opcode, subcode];
    bytes.extend_from_slice(&value.to_le_bytes());
    bytes
}

fn pair_record(opcode: u8, subcode: u8, first: u16, second: u16) -> Vec<u8> {
    let mut bytes = half_record(opcode, subcode, first);
    bytes.extend_from_slice(&second.to_le_bytes());
    bytes
}

fn style_records(style: PageStyle) -> Vec<u8> {
    [
        pair_record(2, 0x20, style.colour as u16, (style.colour >> 16) as u16),
        pair_record(2, 0x21, style.shadow as u16, (style.shadow >> 16) as u16),
        pair_record(3, 0x20, style.dimensions.width, style.dimensions.height),
        vec![5, style.font_page],
        half_record(7, 0x10, style.speed as u16),
    ]
    .concat()
}

fn packet_bytes(parts: &[Vec<u8>], glyphs: u32) -> Vec<u8> {
    let mut bytes = glyphs.to_le_bytes().to_vec();
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&pair_record(0x0F, 0x25, 0, glyphs as u16));
    bytes.extend(parts.concat());
    bytes.extend_from_slice(&[0, 0]);
    bytes
}

fn glyph(word: u16) -> Vec<u8> {
    word.to_le_bytes().to_vec()
}

fn runtime(packet: &MessagePacket<'_>) -> TalkRuntime {
    let mut talk = TalkRuntime::new(TalkConfig {
        initial_style: BODY,
        ..TalkConfig::default()
    });
    assert!(talk.start(packet));
    talk
}

#[test]
fn ruby_restores_only_fields_in_both_masks_in_layout_pages_and_live_state() -> io::Result<()> {
    let mut cases = vec![(0xFF, 0xFF), (0xFF, 0), (0, 0xFF), (0x55, 0xAA)];
    for bit in [1, 2, 4, 8, 0x10, 0x20, 0x40, 0x80] {
        cases.extend([(bit, 0xFF), (0xFF, bit)]);
    }
    for (begin, end) in cases {
        let raw = packet_bytes(
            &[
                half_record(9, 0x10, begin),
                style_records(ANNOTATION),
                pair_record(4, 0x20, 101, 202),
                glyph(0x60),
                half_record(9, 0x11, end),
                glyph(0x61),
                pair_record(0x0F, 0x20, 120, 3),
                pair_record(0x0F, 0x25, 0, 1),
                glyph(0x62),
            ],
            3,
        );
        let packet = MessagePacket::parse(0, &raw, BODY, 128)?;
        let page = packet.layout(0, [11, 22], &FixedPitch).unwrap();
        let mask = begin & end;
        let expected = PageStyle {
            colour: if mask & 1 != 0 {
                BODY.colour
            } else {
                ANNOTATION.colour
            },
            shadow: if mask & 2 != 0 {
                BODY.shadow
            } else {
                ANNOTATION.shadow
            },
            dimensions: Dimensions {
                width: if mask & 0x10 != 0 {
                    BODY.dimensions.width
                } else {
                    ANNOTATION.dimensions.width
                },
                height: if mask & 0x20 != 0 {
                    BODY.dimensions.height
                } else {
                    ANNOTATION.dimensions.height
                },
            },
            speed: if mask & 0x80 != 0 {
                BODY.speed
            } else {
                ANNOTATION.speed
            },
            font_page: if mask & 0x40 != 0 {
                BODY.font_page
            } else {
                ANNOTATION.font_page
            },
        };
        assert_eq!(page.style, expected, "layout masks {begin:02X}/{end:02X}");
        assert_eq!(
            packet.pages[1].style, expected,
            "next page masks {begin:02X}/{end:02X}"
        );
        let after = page
            .revealed_glyphs(usize::MAX)
            .find(|placed| placed.word == 0x61)
            .unwrap();
        if mask & 4 != 0 {
            assert_eq!(after.x, 11, "restored X masks {begin:02X}/{end:02X}");
        }
        if mask & 8 != 0 {
            assert_eq!(after.y, 22, "restored Y masks {begin:02X}/{end:02X}");
        }
        assert_eq!(after.dimensions, expected.dimensions);
        assert_eq!(after.font_page, expected.font_page);
        assert_eq!(after.colour, expected.colour);

        let mut talk = runtime(&packet);
        for _ in 0..40 {
            talk.step(&packet, &FixedPitch, PadInput::none())?;
            if talk.revealed() == 2 {
                break;
            }
        }
        assert_eq!(talk.revealed(), 2);
        assert_eq!(
            talk.snapshot(0).style,
            expected,
            "live masks {begin:02X}/{end:02X}"
        );
    }
    Ok(())
}

#[test]
fn a_second_begin_replaces_the_saved_record_and_end_releases_it() -> io::Result<()> {
    let third = PageStyle {
        colour: 0x0123_4567,
        speed: 0x0100,
        ..BODY
    };
    let raw = packet_bytes(
        &[
            half_record(9, 0x11, 0xFF),
            glyph(0x60),
            half_record(9, 0x10, 0xFF),
            style_records(ANNOTATION),
            pair_record(4, 0x20, 101, 202),
            half_record(9, 0x10, 0xFF),
            style_records(third),
            pair_record(4, 0x20, 303, 404),
            glyph(0x61),
            half_record(9, 0x11, 0xFF),
            glyph(0x62),
            half_record(9, 0x11, 0xFF),
            glyph(0x63),
            pair_record(0x0F, 0x20, 120, 3),
            pair_record(0x0F, 0x25, 0, 1),
            glyph(0x64),
        ],
        5,
    );
    let packet = MessagePacket::parse(0, &raw, BODY, 128)?;
    let page = packet.layout(0, [11, 22], &FixedPitch).unwrap();
    assert_eq!(page.style, ANNOTATION);
    assert_eq!(packet.pages[1].style, ANNOTATION);
    let placed = |word| {
        *page
            .revealed_glyphs(usize::MAX)
            .find(|glyph| glyph.word == word)
            .unwrap()
    };
    assert_eq!(
        placed(0x60).dimensions,
        BODY.dimensions,
        "end without a save is inert"
    );
    assert_eq!([placed(0x62).x, placed(0x62).y], [101, 202]);
    assert_eq!(
        [placed(0x63).x, placed(0x63).y],
        [117, 202],
        "the second end cannot pop an older save"
    );
    let mut talk = runtime(&packet);
    for _ in 0..40 {
        talk.step(&packet, &FixedPitch, PadInput::none())?;
        if talk.revealed() == 4 {
            break;
        }
    }
    assert_eq!(talk.revealed(), 4);
    assert_eq!(talk.snapshot(0).style, ANNOTATION);
    Ok(())
}

#[test]
fn zero_speed_ruby_keeps_body_text_on_its_seven_tick_cadence() -> io::Result<()> {
    let raw = packet_bytes(
        &[
            glyph(0x60),
            half_record(9, 0x10, 0xBC),
            half_record(7, 0x10, 0),
            glyph(0x61),
            glyph(0x62),
            glyph(0x63),
            half_record(9, 0x11, 0xBC),
            glyph(0x64),
            glyph(0x65),
            glyph(0x66),
            pair_record(0x0F, 0x20, 120, 3),
        ],
        7,
    );
    let packet = MessagePacket::parse(0, &raw, BODY, 128)?;
    let mut talk = runtime(&packet);
    let mut revealed_at = [None; 7];
    for tick in 0..50 {
        talk.step(&packet, &FixedPitch, PadInput::none())?;
        for at in revealed_at.iter_mut().take(talk.revealed()) {
            at.get_or_insert(tick);
        }
    }
    let ticks = revealed_at.map(Option::unwrap);
    assert_eq!(ticks[1], ticks[2], "ruby stays instantaneous");
    assert_eq!(ticks[2], ticks[3]);
    assert_eq!(ticks[5] - ticks[4], 7);
    assert_eq!(ticks[6] - ticks[5], 7);
    assert_eq!(talk.snapshot(50).style.speed, 0x0700);
    Ok(())
}

#[test]
fn cloning_mid_ruby_preserves_the_saved_body_style() -> io::Result<()> {
    let raw = packet_bytes(
        &[
            half_record(9, 0x10, 0xFF),
            style_records(ANNOTATION),
            glyph(0x60),
            glyph(0x61),
            glyph(0x62),
            glyph(0x63),
            glyph(0x64),
            half_record(9, 0x11, 0xFF),
            glyph(0x65),
            glyph(0x66),
            pair_record(0x0F, 0x20, 120, 3),
        ],
        7,
    );
    let packet = MessagePacket::parse(0, &raw, BODY, 128)?;
    let mut talk = runtime(&packet);
    for _ in 0..20 {
        talk.step(&packet, &FixedPitch, PadInput::none())?;
        if talk.revealed() > 0 {
            break;
        }
    }
    assert!(
        (1..5).contains(&talk.revealed()),
        "clone while the save is live"
    );
    assert_eq!(talk.snapshot(0).style, ANNOTATION);
    let mut restored = talk.clone();
    for tick in 0..50 {
        talk.step(&packet, &FixedPitch, PadInput::none())?;
        restored.step(&packet, &FixedPitch, PadInput::none())?;
        assert_eq!(restored.snapshot(tick), talk.snapshot(tick));
    }
    assert_eq!(restored.revealed(), 7);
    assert_eq!(restored.snapshot(50).style, BODY);
    Ok(())
}
