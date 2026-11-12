//! Original boot assets decoded from the selected disc (or the boot logo PNG
//! an active mod gives), never from savestates.
use lycoris_core::{DiskIndex, GameBuild};
use lycoris_formats::{
    build, fis, slz,
    source::{DEFAULT_READ_LIMIT, open_source},
};
use std::path::Path;

/// The largest width or height a mod's boot logo PNG may have.
pub(crate) const MOD_LOGO_MAX_SIDE: usize = 8192;

/// The most the PNG decoder may allocate for its own buffers (rows, chunks);
/// the picture itself is bounded by [`MOD_LOGO_MAX_SIDE`].
const MOD_LOGO_DECODER_BYTES: usize = 32 * 1024 * 1024;

/// Where the boot logo texture comes from, which decides how it is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LogoSource {
    /// The disc's own logo: the retail texels and size.
    Disc,
    /// A mod's PNG (`builtin/boot/enix-logo`): the whole image, as wide as
    /// the disc's logo.
    Mod,
}

/// The boot logo for the game at `path`: the active mods' PNG when one is
/// given and decodes to at most `max_side` texels a side, else the disc's
/// own logo. A PNG that cannot be shown is reported and the disc's logo is
/// used instead.
pub(crate) fn load_logo(
    path: &Path,
    max_side: usize,
) -> Result<(egui::ColorImage, LogoSource), String> {
    if let Some(png) = crate::mods_state::logo_png() {
        match decode_logo_png(&png, max_side.min(MOD_LOGO_MAX_SIDE)) {
            Ok(image) => return Ok((image, LogoSource::Mod)),
            Err(error) => crate::mods_load::append_log(&format!(
                "mods: problem: builtin/boot/enix-logo: the PNG is not shown ({error}); the disc's logo shows"
            )),
        }
    }
    load_disc_logo(path).map(|image| (image, LogoSource::Disc))
}

/// Decode a mod's logo PNG to unmultiplied RGBA. Every PNG colour type and
/// bit depth is accepted (16-bit samples keep their high byte, a palette's
/// tRNS gives alpha); an empty image, one wider or taller than `max_side`,
/// or one the decoder cannot read is an error.
pub(crate) fn decode_logo_png(bytes: &[u8], max_side: usize) -> Result<egui::ColorImage, String> {
    let mut decoder = png::Decoder::new_with_limits(
        std::io::Cursor::new(bytes),
        png::Limits {
            bytes: MOD_LOGO_DECODER_BYTES,
        },
    );
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let (width, height) = decoder
        .read_header_info()
        .map_err(|error| error.to_string())?
        .size();
    let width = usize::try_from(width).map_err(|_| "the PNG is too wide".to_owned())?;
    let height = usize::try_from(height).map_err(|_| "the PNG is too tall".to_owned())?;
    if width == 0 || height == 0 {
        return Err("the PNG is empty".to_owned());
    }
    if width > max_side || height > max_side {
        return Err(format!(
            "the PNG is {width} x {height}; the largest allowed is {max_side} x {max_side}"
        ));
    }
    let mut reader = decoder.read_info().map_err(|error| error.to_string())?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| "the PNG is too large to decode".to_owned())?;
    let mut buffer = Vec::new();
    buffer
        .try_reserve_exact(size)
        .map_err(|_| "no memory for the PNG".to_owned())?;
    buffer.resize(size, 0);
    let frame = reader
        .next_frame(&mut buffer)
        .map_err(|error| error.to_string())?;
    if (frame.width as usize, frame.height as usize) != (width, height)
        || frame.bit_depth != png::BitDepth::Eight
    {
        return Err(format!(
            "the PNG decoded to an unexpected {} x {} {:?} picture",
            frame.width, frame.height, frame.bit_depth
        ));
    }
    let samples = frame.color_type.samples();
    let pixels = width * height;
    if buffer.len() < pixels * samples {
        return Err("the PNG decoded short".to_owned());
    }
    buffer.truncate(pixels * samples);
    let rgba = if frame.color_type == png::ColorType::Rgba {
        buffer
    } else {
        let mut rgba = Vec::new();
        rgba.try_reserve_exact(pixels * 4)
            .map_err(|_| "no memory for the PNG".to_owned())?;
        match frame.color_type {
            png::ColorType::Grayscale => {
                for &gray in &buffer {
                    rgba.extend_from_slice(&[gray, gray, gray, u8::MAX]);
                }
            }
            png::ColorType::GrayscaleAlpha => {
                for pixel in buffer.chunks_exact(2) {
                    rgba.extend_from_slice(&[pixel[0], pixel[0], pixel[0], pixel[1]]);
                }
            }
            png::ColorType::Rgb => {
                for pixel in buffer.chunks_exact(3) {
                    rgba.extend_from_slice(pixel);
                    rgba.push(u8::MAX);
                }
            }
            png::ColorType::Rgba => rgba.extend_from_slice(&buffer),
            png::ColorType::Indexed => {
                return Err("the PNG's palette was not expanded".to_owned());
            }
        }
        rgba
    };
    Ok(egui::ColorImage::from_rgba_unmultiplied(
        [width, height],
        &rgba,
    ))
}

/// The Enix logo `ucLogoTextureDat` that CTitle's LogoRun draws before map 990,
/// read from the title overlay (disc file 27) at its per-build address. Any
/// other build, or any failure, is an error the caller treats as "no logo".
fn load_disc_logo(path: &Path) -> Result<egui::ColorImage, String> {
    let load = || -> std::io::Result<egui::ColorImage> {
        let source = open_source(path, DEFAULT_READ_LIMIT)?;
        let logo_address: u32 = match build::identify(source.as_ref())?.build {
            GameBuild::Usa => 0x0039_0580,
            GameBuild::Japan => 0x0039_0300,
            build => {
                return Err(std::io::Error::other(format!(
                    "no known logo address for build {build:?}"
                )));
            }
        };
        let disk = DiskIndex(27);
        let packed = source.read_range(disk, 0, source.size(disk)?)?;
        let overlays = slz::decode_chain(&packed, 4 * 1024 * 1024, 4)?;
        let overlay = overlays
            .first()
            .ok_or_else(|| std::io::Error::other("Missing title overlay"))?;
        let base_bytes: [u8; 4] = overlay
            .get(8..12)
            .ok_or_else(|| std::io::Error::other("Short title overlay"))?
            .try_into()
            .map_err(std::io::Error::other)?;
        let base = u32::from_le_bytes(base_bytes);

        let offset = logo_address
            .checked_sub(base)
            .ok_or_else(|| std::io::Error::other("Invalid title overlay base"))?
            as usize;
        let encoded = overlay
            .get(offset..)
            .ok_or_else(|| std::io::Error::other("Logo is outside title overlay"))?;
        let textures = slz::decode_chain(encoded, 1024 * 1024, 1)?;
        let texture = textures
            .first()
            .ok_or_else(|| std::io::Error::other("Missing logo texture"))?;
        let image = fis::parse(texture, 0, 1024 * 1024)?;
        let rgba = if image.psm == 0 {
            image.direct_rgba(texture, 1024 * 1024)?
        } else {
            image.indexed_rgba(texture, 0, 1024 * 1024, 4 * 1024 * 1024)?
        }
        .into_scale(fis::AlphaScale::Host8Bit)?;
        Ok(egui::ColorImage::from_rgba_unmultiplied(
            [rgba.dimensions[0] as usize, rgba.dimensions[1] as usize],
            rgba.pixels.as_flattened(),
        ))
    };
    load().map_err(|error| error.to_string())
}
