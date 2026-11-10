use lycoris_core::{DiskIndex, digest::Digest};
use lycoris_engine::world::application::TaskArtifact;
use lycoris_formats::{
    slz,
    source::{AssetSource, DEFAULT_READ_LIMIT},
};
use std::{io, sync::Arc};

const DECODE_LIMIT: usize = 16 * 1024 * 1024;
const SEGMENT_LIMIT: usize = 4;

pub fn prepare(source: &dyn AssetSource, number: u8) -> io::Result<Option<TaskArtifact>> {
    let (disk, overlay_index) = match number {
        1 => (27, 2),
        2 => (28, 3),
        3 => (30, 5),
        4 => (29, 4),
        5 => (31, 6),
        _ => return Ok(None),
    };
    let disk_index = DiskIndex(disk);
    let size = match source.size(disk_index) {
        Ok(0) => return Ok(None),
        Ok(size) => size,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if size > DEFAULT_READ_LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "task overlay exceeds source read limit",
        ));
    }
    let raw = source.read_range(disk_index, 0, size)?;
    if raw.len() as u64 != size {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "task overlay source read was short",
        ));
    }
    let decoded = if matches!(raw.get(..3), Some(b"SLZ" | b"SLE")) {
        slz::decode_chain(&raw, DECODE_LIMIT, SEGMENT_LIMIT)?
            .into_iter()
            .next()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "empty task overlay"))?
    } else {
        raw
    };
    if decoded.len() < 0x40 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "short task overlay",
        ));
    }
    let word = |offset: usize| u32::from_le_bytes(decoded[offset..offset + 4].try_into().unwrap());
    let base = word(8);
    let text = word(12);
    let data = word(16);
    if word(0) != 0
        || word(4) != overlay_index
        || base == 0
        || (0x40_u64 + u64::from(text) + u64::from(data)) != decoded.len() as u64
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "task overlay header/index mismatch",
        ));
    }
    let mut hash = Digest::new();
    hash.update(&decoded);
    let decoded: Arc<[u8]> = Arc::from(decoded);
    lycoris_core::snapshot::disc::note(
        &decoded,
        lycoris_core::snapshot::disc::DiscKey::TaskArtifact { number },
    );
    Ok(Some(TaskArtifact {
        number,
        disk,
        overlay_index,
        sha256: hash.finish_hex(),
        decoded,
    }))
}
#[cfg(test)]
#[path = "../tests/unit/task_artifact/tests.rs"]
mod tests;
