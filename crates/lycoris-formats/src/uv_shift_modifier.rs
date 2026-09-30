use crate::{chain::Segment, reader::Reader};
use std::io;

pub fn initial_lanes(segment: &Segment<'_>) -> io::Result<[u32; 2]> {
    if segment.magic != *b"IDOM" {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "UV modifier requires IDOM segment",
        ));
    }
    let read = |offset: usize| -> io::Result<u32> {
        Reader::new(segment.data)
            .u32(offset)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "short UV modifier segment"))
    };
    Ok([read(0x18)?, read(0x1c)?])
}
#[cfg(test)]
#[path = "../tests/unit/uv_shift_modifier/tests.rs"]
mod tests;
