//! Source qualification for the port's ordinary virtual GS provider.
//! Retail USA and Japanese builds, and modified discs that keep either
//! product code, are admitted by their identified build alone; this proves
//! the admitted native code path, not historical interrupt timing.
use lycoris_core::GameBuild;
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

/// Returns the fixed ordinary virtual GS identity label for the USA and
/// Japanese builds. The label is the same for both (it is folded into the
/// global visual digest, so USA digests stay unchanged); `Debug` and
/// `Unknown` sources are not served.
pub fn qualify(
    _path: &Path,
    _assets: &super::SourceAssets,
    build: GameBuild,
) -> io::Result<Option<[u8; 32]>> {
    if !matches!(build, GameBuild::Usa | GameBuild::Japan) {
        return Ok(None);
    }
    Ok(Some(
        lycoris_engine::world::global_visual::ORDINARY_USA_VIRTUAL_GS,
    ))
}

#[cfg(test)]
#[path = "../tests/unit/native_visual/tests.rs"]
mod tests;
