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
