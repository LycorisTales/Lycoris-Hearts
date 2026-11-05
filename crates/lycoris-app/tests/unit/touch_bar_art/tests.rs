use super::*;
use lycoris_render::{blend::BlendMode, overlay::TextureRef};

fn quad(rect: [f64; 4], corner: u32, texture: Option<TextureRef>, blend: BlendMode) -> OverlayItem {
    let mut item = overlay::plane_quad(
        overlay::PlaneRect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        },
        [corner; 4],
        texture,
        900,
        0,
    );
    item.rect = rect;
    item.blend = blend;
    item
}

#[test]
fn rasterize_modulates_nearest_texels_and_blends_in_painter_order() -> io::Result<()> {
    let key = TextureKey { id: 7, revision: 1 };
    let image = OverlayImage::new(
        key,
        &lycoris_formats::fis::RgbaImage {
            dimensions: [2, 1],
            pixels: vec![[200, 0, 0, 128], [0, 100, 0, 128]],
            alpha: lycoris_formats::fis::AlphaScale::GsStored,
        },
    )?;
    let textured = quad(
        [0.0, 0.0, 2.0, 1.0],
        0x8080_8080,
        Some(TextureRef {
            key,
            uv: [0.0, 0.0, 1.0, 1.0],
        }),
        BlendMode::Alpha,
    );
    // Half-alpha white over the right texel only, drawn after (same priority,
    // later sequence).
    let mut veil = quad([1.0, 0.0, 1.0, 1.0], 0x40FF_FFFF, None, BlendMode::Alpha);
    veil.sequence = 1;
    let picture = rasterize(
        &[veil, textured],
        &[image],
        [0.0, 0.0, 2.0, 1.0],
        2.0,
        false,
    )?;
    assert_eq!((picture.width, picture.height), (4, 2));
    let at = |x: usize, y: usize| &picture.rgba[(y * 4 + x) * 4..(y * 4 + x) * 4 + 4];
    assert_eq!(at(0, 0), [200, 0, 0, 255]);
    assert_eq!(at(1, 1), [200, 0, 0, 255]);
    // d + ((255 - d) * 64 >> 7) on each lane: 0 -> 127, 100 -> 177.
    assert_eq!(at(2, 0), [127, 177, 127, 255]);
    assert_eq!(at(3, 1), [127, 177, 127, 255]);
    Ok(())
}

#[test]
fn colourless_dark_ink_in_texels_or_vertex_colour_is_drawn_light() -> io::Result<()> {
    let image = |pixels: Vec<[u8; 4]>| {
        OverlayImage::new(
            TextureKey { id: 1, revision: 1 },
            &lycoris_formats::fis::RgbaImage {
                dimensions: [pixels.len() as u32, 1],
                pixels,
                alpha: lycoris_formats::fis::AlphaScale::GsStored,
            },
        )
    };
    let whole = [0.0, 0.0, 1.0, 1.0];
    let neutral = [0x8080_8080; 4];
    let digits = [0x8007_0C14; 4];
    // The party info window: dark grey texels, transparent surround.
    let stats = image(vec![[40, 36, 32, 128], [0, 0, 0, 0]])?;
    assert_eq!(ink(&stats, whole, neutral), Ink::Texels);
    // The camp's font and digits: white texels (faint grey edges) under the
    // camp's dark ink colour.
    let font = image(vec![[243, 243, 230, 127], [135, 135, 135, 20]])?;
    assert_eq!(ink(&font, whole, digits), Ink::Colour);
    // The HP trough's translucent shade, a coloured gauge and a face are art.
    assert_eq!(ink(&font, whole, [0x4B28_3737; 4]), Ink::None);
    assert_eq!(ink(&font, whole, [0x6405_2355; 4]), Ink::None);
    assert_eq!(
        ink(&image(vec![[149, 105, 68, 128]])?, whole, neutral),
        Ink::None
    );
    assert_eq!(light_texel([40, 40, 40, 100]), [215, 215, 215, 100]);
    assert_eq!(light_corner(0x8007_0C14), 0x8072_7272);
    Ok(())
}

#[test]
fn the_money_window_is_cut_to_its_number_with_a_continuous_tint() {
    let key = TextureKey { id: 3, revision: 1 };
    let mut plate = quad(
        [0.0, 0.0, 300.0, 50.0],
        0x8080_8080,
        Some(TextureRef {
            key,
            uv: [0.0, 0.0, 1.0, 1.0],
        }),
        BlendMode::Alpha,
    );
    plate.corners = [0x8000_0000, 0x8060_6060, 0x8000_0000, 0x8060_6060];
    let digit = quad(
        [200.0, 10.0, 20.0, 25.0],
        0x8007_0C14,
        None,
        BlendMode::Alpha,
    );
    let drawn = trim_money(Drawn {
        items: vec![plate, digit],
        ..Drawn::default()
    });
    // 16 kept past the left edge, 12 before the digit: 172 cut out.
    let spans: Vec<[f64; 4]> = drawn
        .items
        .iter()
        .filter_map(|item| bounds(std::slice::from_ref(item)))
        .collect();
    assert_eq!(
        spans,
        [
            [0.0, 0.0, 16.0, 50.0],
            [16.0, 0.0, 128.0, 50.0],
            [28.0, 10.0, 48.0, 35.0]
        ]
    );
    let uv = |index: usize| {
        drawn.items[index]
            .texture
            .as_ref()
            .map(|texture| texture.uv)
    };
    assert_eq!(uv(0), Some([0.0, 0.0, 16.0 / 300.0, 1.0]));
    assert_eq!(uv(1), Some([188.0 / 300.0, 0.0, 1.0, 1.0]));
    // The tint runs over the 128-unit strip: 1/8 of the way at the join.
    assert_eq!(drawn.items[0].corners[1], 0x800C_0C0C);
    assert_eq!(drawn.items[1].corners[0], drawn.items[0].corners[1]);
    assert_eq!(drawn.items[1].corners[1], 0x8060_6060);
}

/// Source-backed preview: `LYCORIS_GAME_PATH=<iso> LYCORIS_TOUCH_BAR_DUMP=<dir>
/// cargo test -p lycoris-app touch_bar_art -- --ignored` writes the default
/// bar and one popover as Touch Bar-sized strips, `bar.png` and `popover.png`.
#[test]
#[ignore]
fn dump_touch_bar_pictures() -> io::Result<()> {
    let (Some(path), Some(out)) = (
        std::env::var_os("LYCORIS_GAME_PATH"),
        std::env::var_os("LYCORIS_TOUCH_BAR_DUMP"),
    ) else {
        return Ok(());
    };
    let out = std::path::PathBuf::from(out);
    let source = lycoris_formats::source::open_source(
        std::path::Path::new(&path),
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let build = lycoris_formats::build::identify(source.as_ref())?.build;
    let art = TouchBarArt::load(source.as_ref(), build)?;
    let names = lycoris_session_assets::item_window::CharaNameWords::load(source.as_ref(), build)?;
    let member = |character: u16, hp: u32, ailment: u8, leader: bool| {
        let mut name_words = [0; 16];
        for (word, glyph) in name_words.iter_mut().zip(names.words(character)) {
            *word = glyph;
        }
        CampPartyCard {
            character,
            name_words,
            level: 12,
            experience_group: 0,
            total_experience: 1234,
            hp,
            max_hp: 240,
            skill: 1,
            skill_rank: 2,
            skill_known: true,
            face_variant: 0,
            leader,
            ailment,
        }
    };
    let info = |character: u16| PartyCharacterInfo {
        character,
        level: 12,
        experience_left: 0,
        hp: 180,
        max_hp: 240,
        strength: 55,
        defense: 44,
        evasion: 33,
        luck: 22,
        skill: 1,
        skill_rank: 2,
        skill_known: true,
        face_variant: 0,
    };
    // The leader is the character with the longest name whose card draws a
    // face, after Jack, the default.
    let mut leaders: Vec<u16> = (2..names.records() as u16)
        .filter(|character| {
            art.card(&member(*character, 180, 0, true))
                .is_ok_and(|(drawn, _)| {
                    !drawn
                        .notes
                        .iter()
                        .any(|note| note.contains("camp-face-missing"))
                })
        })
        .collect();
    leaders.sort_by_key(|character| std::cmp::Reverse(names.words(*character).len()));
    let (leader, pictures) = leaders
        .into_iter()
        .find_map(|leader| {
            let facts = PartyFacts {
                camp: CampPresentation {
                    party: [
                        Some(member(leader, 180, 0, true)),
                        Some(member(1, 120, 1, false)),
                        Some(member(1, 0, 0, false)),
                        None,
                        None,
                    ],
                    current_character: 1,
                    money: 4321,
                    vp_gauge: 65,
                    clock: 15 * 216_000,
                },
                info: [Some(info(leader)), Some(info(1)), Some(info(1)), None, None],
            };
            art.pictures(&facts).ok().map(|pictures| (leader, pictures))
        })
        .ok_or_else(|| io::Error::other("no character draws a party card"))?;
    eprintln!(
        "{build:?} leader {leader}, {} name words",
        names.words(leader).len()
    );
    let strip = |name: &str, parts: Vec<&Picture>| -> io::Result<()> {
        const GAP: u32 = 16;
        let width: u32 = parts.iter().map(|part| part.width + GAP).sum();
        let mut rgba = [0, 0, 0, 255].repeat((width * BAR_PIXELS) as usize);
        let mut x0 = 0;
        for part in parts {
            assert_eq!(part.height, BAR_PIXELS);
            for y in 0..part.height as usize {
                let from = y * part.width as usize * 4;
                let to = (y * width as usize + x0) * 4;
                rgba[to..to + part.width as usize * 4]
                    .copy_from_slice(&part.rgba[from..from + part.width as usize * 4]);
            }
            x0 += (part.width + GAP) as usize;
        }
        let file = std::fs::File::create(out.join(format!("{name}.png")))?;
        let mut encoder = png::Encoder::new(file, width, BAR_PIXELS);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .and_then(|mut writer| writer.write_image_data(&rgba))
            .map_err(io::Error::other)
    };
    let mut bar: Vec<&Picture> = pictures
        .members
        .iter()
        .flatten()
        .map(|member| &member.portrait)
        .collect();
    bar.extend(&pictures.status);
    strip("bar", bar)?;
    let first = pictures.members[0]
        .as_ref()
        .ok_or_else(|| io::Error::other("no leader"))?;
    strip(
        "popover",
        first.details.iter().map(|detail| &detail.picture).collect(),
    )?;
    Ok(())
}
