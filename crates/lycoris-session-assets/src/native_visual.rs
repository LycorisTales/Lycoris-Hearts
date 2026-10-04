//! Exact USA source qualification for the port's ordinary virtual GS provider.
//! This proves the admitted native code, not historical interrupt timing.
use lycoris_core::{DiskIndex, GameBuild, sha256::Sha256};
use std::{io, path::Path};

/// The same source code proof admits CPU MainLoop initialization independently
/// from the caller's optional virtual GS/video consumer installation.
pub fn qualify_persistence(
    path: &Path,
    assets: &super::SourceAssets,
    build: GameBuild,
) -> io::Result<Option<[u8; 32]>> {
    Ok(qualify(path, assets, build)?
        .map(|_| lycoris_engine::world::global_visual::ORDINARY_USA_PERSISTENCE))
}

pub fn qualify(
    path: &Path,
    assets: &super::SourceAssets,
    build: GameBuild,
) -> io::Result<Option<[u8; 32]>> {
    if build != GameBuild::Usa {
        return Ok(None);
    }
    let Some((boot, revision)) = super::bgm_work::read_boot(path)? else {
        return Ok(None);
    };
    if Sha256::digest_hex(&boot)
        != "98a2dcb45c44915c666639fa7946224d2a0d0da4eb12630e2283693ac68f5440"
    {
        return Ok(None);
    }
    let before = assets.source.revision()?;
    let size = assets.source.size(DiskIndex(2))?;
    if size > 16 * 1024 * 1024 {
        return Ok(None);
    }
    let encoded_step0 = assets.source.read_range(DiskIndex(2), 0, size)?;
    assets.source.validate_revision(&before)?;
    revision.validate()?;
    // Disk2 is the original SLZ/SLE container. rsdis's USA identity is the
    // decoded overlay, including its64-byte native overlay header.
    let step0 = if matches!(encoded_step0.get(..3), Some(b"SLZ" | b"SLE")) {
        let mut blocks = lycoris_formats::slz::decode_chain(&encoded_step0, 16 * 1024 * 1024, 1)?;
        if blocks.len() != 1 {
            return Ok(None);
        }
        blocks.remove(0)
    } else {
        encoded_step0
    };
    if Sha256::digest_hex(&step0)
        != "eb01efa9d137fab19599d106c04b0a5f54535658ce26c6d45eb08d4e3e7dc570"
    {
        return Ok(None);
    }
    Ok(Some(
        lycoris_engine::world::global_visual::ORDINARY_USA_VIRTUAL_GS,
    ))
}

#[cfg(test)]
#[path = "../tests/unit/native_visual/tests.rs"]
mod tests;
