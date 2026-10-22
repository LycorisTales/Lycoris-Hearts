//! Original boot assets decoded from the selected disc, never from savestates.
use lycoris_core::{DiskIndex, GameBuild};
use lycoris_formats::{
    build, fis, slz,
    source::{DEFAULT_READ_LIMIT, open_source},
};
use std::path::Path;

/// The Enix logo `ucLogoTextureDat` that CTitle's LogoRun draws before map 990,
/// read from the title overlay (disc file 27) at its per-build address. Any
/// other build, or any failure, is an error the caller treats as "no logo".
pub(crate) fn load_logo(path: &Path) -> Result<egui::ColorImage, String> {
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
