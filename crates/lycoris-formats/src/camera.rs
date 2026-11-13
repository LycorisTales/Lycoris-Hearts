use crate::reader::Reader;
use std::io;

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct CameraRecord {
    pub angle_260: f32,
    pub target_node: u32,
    pub offset_298: f32,
    pub offset_2a8: f32,
    pub field_274: f32,
    /// Nonzero installs the two offsets and clears the camera's `flag_3dd`.
    pub use_offsets: u32,
}

pub fn parse(payload: &[u8]) -> io::Result<CameraRecord> {
    let r = Reader::new(payload);
    let read = |offset| {
        r.u32(offset)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    };
    Ok(CameraRecord {
        angle_260: f32::from_bits(read(0)?),
        target_node: read(4)?,
        offset_298: f32::from_bits(read(8)?),
        offset_2a8: f32::from_bits(read(12)?),
        field_274: f32::from_bits(read(16)?),
        use_offsets: read(20)?,
    })
}
