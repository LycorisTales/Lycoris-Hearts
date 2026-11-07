//! Authored TGIL light payload, before node binding, animation or cone rebuild.
use crate::reader::Reader;
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LightRecord {
    pub kind: u8,
    pub per_object_direction: u8,
    pub distance_attenuation: u8,
    pub guaranteed_row: u8,
    pub target_node: u32,
    pub colour: [f32; 3],
    pub intensity: f32,
    pub inner_angle: f32,
    pub outer_angle: f32,
    pub attenuation_start: f32,
    pub authored_cone_coefficients: [f32; 2],
    pub spot_cutoff: f32,
    pub attenuation_end: f32,
    pub group_mask: u32,
    pub attenuation_kind: u8,
    pub casts_shadow: u8,
    pub attenuation_cull: u8,
    pub additional_only: u8,
    pub shadow_weight_scale: f32,
    pub additional_enabled: u8,
    pub flag_41: u8,
    pub require_above: u8,
    pub reserved: [u8; 13],
}

/// Parse the payload excluding the chain's 16-byte header. Unknown flag/kind
/// bytes and float bit patterns are preserved for runtime interpretation.
pub fn parse(payload: &[u8]) -> io::Result<LightRecord> {
    if payload.len() != 0x50 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "TGIL payload must be 0x50 bytes",
        ));
    }
    let reader = Reader::new(payload);
    let word = |offset| reader.u32(offset).map_err(io::Error::other);
    let float = |offset| word(offset).map(f32::from_bits);
    Ok(LightRecord {
        kind: payload[0],
        per_object_direction: payload[1],
        distance_attenuation: payload[2],
        guaranteed_row: payload[3],
        target_node: word(4)?,
        colour: [float(8)?, float(12)?, float(16)?],
        intensity: float(0x14)?,
        inner_angle: float(0x18)?,
        outer_angle: float(0x1c)?,
        attenuation_start: float(0x20)?,
        authored_cone_coefficients: [float(0x24)?, float(0x28)?],
        spot_cutoff: float(0x2c)?,
        attenuation_end: float(0x30)?,
        group_mask: word(0x34)?,
        attenuation_kind: payload[0x38],
        casts_shadow: payload[0x39],
        attenuation_cull: payload[0x3a],
        additional_only: payload[0x3b],
        shadow_weight_scale: float(0x3c)?,
        additional_enabled: payload[0x40],
        flag_41: payload[0x41],
        require_above: payload[0x42],
        reserved: reader.array(0x43).map_err(io::Error::other)?,
    })
}
