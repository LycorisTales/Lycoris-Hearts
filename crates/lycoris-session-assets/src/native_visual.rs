//! Source qualification for the host AA and persistence main-loop receipts.
//! The USA and Japanese builds, and modified discs that keep either product
//! code, are admitted by their identified build alone; this proves the
//! admitted code path, not interrupt timing.
use lycoris_core::GameBuild;
use std::{io, path::Path};

/// The same source code proof admits CPU persistence initialization
/// independently from the host AA main-loop receipt.
pub fn qualify_persistence(
    path: &Path,
    assets: &super::SourceAssets,
    build: GameBuild,
) -> io::Result<Option<[u8; 32]>> {
    Ok(qualify(path, assets, build)?
        .map(|_| lycoris_engine::world::global_visual::ORDINARY_USA_PERSISTENCE))
}

/// Returns the fixed host AA main-loop identity label for the USA and
/// Japanese builds. The label is the same for both (it is folded into the
/// global visual digest); `Debug` and `Unknown` sources are not served.
pub fn qualify(
    _path: &Path,
    _assets: &super::SourceAssets,
    build: GameBuild,
) -> io::Result<Option<[u8; 32]>> {
    if !matches!(build, GameBuild::Usa | GameBuild::Japan) {
        return Ok(None);
    }
    Ok(Some(
        lycoris_engine::world::global_visual::ORDINARY_USA_HOST_AA,
    ))
}

#[cfg(test)]
#[path = "../tests/unit/native_visual/tests.rs"]
mod tests;
