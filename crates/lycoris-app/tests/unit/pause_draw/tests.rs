use super::*;
use lycoris_formats::fis::{AlphaScale, RgbaImage};
use lycoris_render::overlay::{Aspect, Placement};

#[test]
fn native_packet_geometry_and_decal_keep_the_palette_colour() -> io::Result<()> {
    let image = RgbaImage {
        dimensions: [512, 256],
        pixels: vec![[164, 82, 41, 128]; 512 * 256],
        alpha: AlphaScale::GsStored,
    };
    let artwork = PauseArtwork {
        image: OverlayImage::new(TEXTURE_KEY, &image)?,
    };
    let placement = Placement::new([640, 480], Aspect::NARROW)?;
    for frame in 0..4 {
        let (item, retained) = artwork.compose(PauseSprite { frame }, 37)?;
        assert_eq!(retained.pixels[0], [164, 82, 41, 128]);
        assert_eq!(item.corners, [0; 4]);
        // plane_edge rounds the native antialiasing buffer to GS 12.4
        // coordinates before scaling back to output pixels. Keep this
        // subpixel quantization while checking the authored sign placement.
        let expected = [
            [256.0, 208.0],
            [382.0, 208.0],
            [256.0, 270.0],
            [382.0, 270.0],
        ];
        for (actual, expected) in item.pixel_corners(&placement).into_iter().zip(expected) {
            for axis in 0..2 {
                assert!(
                    (actual[axis] - expected[axis]).abs() < 0.05,
                    "pause corner axis{axis}: {} differs from authored {}",
                    actual[axis],
                    expected[axis],
                );
            }
        }
        assert!(matches!(
            item.kind,
            OverlayKind::ScriptSprite {
                tfx: 1,
                tcc: 1,
                filter: 3,
                alpha_fix: None,
                ..
            }
        ));
        assert_eq!(item.blend, BlendMode::Alpha);
        let u = u16::from(frame) * 128;
        assert_eq!(
            item.texture.unwrap().uv,
            [
                f32::from(u + 1) / 512.0,
                65.0 / 256.0,
                f32::from(u + 127) / 512.0,
                127.0 / 256.0
            ]
        );
    }
    Ok(())
}

#[test]
fn actual_usa_system_atlas_contains_four_distinct_pause_frames() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_SOURCE")
        .or_else(|| std::env::var_os("LYCORIS_GAME_PATH"))
        .or_else(|| std::env::var_os("LYCORIS_USA_ISO"))
        .map(std::path::PathBuf::from)
    else {
        eprintln!(
            "skipped: pause atlas requires LYCORIS_GAME_SOURCE, LYCORIS_GAME_PATH or LYCORIS_USA_ISO"
        );
        return Ok(());
    };
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let artwork = PauseArtwork::load(source.as_ref(), GameBuild::Usa)?;
    assert_eq!(artwork.image.dimensions, [512, 256]);
    // Independently decoded from Pause.p2s FIS0x35BD00 and checked against
    // its captured GS PSMT4HL/CSA3 VRAM samples. Keep GS alpha unchanged:
    // this palette's maximum117 is part of the native translucent sign.
    let expected_hashes = [
        0x5949_a87d_7bb2_3e68u64,
        0x9a87_9da9_a803_54e6,
        0xe046_00b1_d328_d27c,
        0x5a65_84f7_2736_865f,
    ];
    let expected_transparent = [855, 840, 922, 865];
    for frame in 0..4 {
        let uv = PauseSprite { frame }.source_uv();
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        let mut transparent = 0;
        let mut maximum_alpha = 0;
        for y in uv[1]..uv[1] + SIGN_SIZE[1] {
            for x in uv[0]..uv[0] + SIGN_SIZE[0] {
                let pixel = artwork.image.pixels[usize::from(y) * 512 + usize::from(x)];
                transparent += usize::from(pixel[3] == 0);
                maximum_alpha = maximum_alpha.max(pixel[3]);
                for byte in pixel {
                    hash ^= u64::from(byte);
                    hash = hash.wrapping_mul(0x100_0000_01b3);
                }
            }
        }
        assert_eq!(
            hash,
            expected_hashes[usize::from(frame)],
            "pause frame{frame}"
        );
        assert_eq!(
            transparent,
            expected_transparent[usize::from(frame)],
            "pause frame{frame}"
        );
        assert_eq!(maximum_alpha, 117, "pause frame{frame}");
    }
    Ok(())
}
