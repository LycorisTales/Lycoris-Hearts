//! Native VU1 add-shader selector 44: replace the emitted alpha byte.
//!
//! USA eng's dispatch entry at 00356380 branches to VU slot 075C,
//! uploaded from 00357828. The shader adds one to the view-space normal Z,
//! limits it above by one, squares it, and writes parameter.x +
//! parameter.w * square through FTOI0.w. It leaves RGB and UV untouched.

use std::io;

pub const SELECTOR: i64 = 44;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fresnel {
    pub bias: f32,
    pub squared_scale: f32,
}

impl Fresnel {
    /// Normals have already passed through the posed native world basis.
    /// VU reads the camera's forward row without normalising either input.
    pub fn alpha(self, normal_world: [f32; 3], view_rows: &[[f32; 4]; 4]) -> io::Result<u8> {
        let mut dot = 1.0f32;
        dot += view_rows[2][0] * normal_world[0];
        dot += view_rows[2][1] * normal_world[1];
        dot += view_rows[2][2] * normal_world[2];
        if !dot.is_finite() || !self.bias.is_finite() || !self.squared_scale.is_finite() {
            return Err(invalid("nonfinite Fresnel alpha input"));
        }
        let limited = if dot < 1.0 { dot } else { 1.0 };
        let square = limited * limited;
        let alpha = self.bias + self.squared_scale * square;
        if !alpha.is_finite() {
            return Err(invalid("nonfinite Fresnel alpha output"));
        }
        // FTOI0 produces a signed word; GIF RGBAQ consumes its low byte.
        // There is no extra colour clamp in this shader.
        Ok((alpha.trunc() as i32) as u8)
    }
}

/// Decode the last selector-44 operation in this record's shader chain.
/// Its parameter address is the matching lane of batch quad 4, and is not
/// a fixed mesh offset. Later operations replace the alpha again.
pub fn record_fresnel(data: &[u8], record_offset: usize) -> io::Result<Option<Fresnel>> {
    let Some((offset, _, _)) = crate::uv_shift::header_packet(data, record_offset)? else {
        return Ok(None);
    };
    let Some(header) = lycoris_formats::vif::unpack(data, offset)? else {
        return Ok(None);
    };
    let mut result = None;
    for lane in 0..header.components.min(4) {
        let selector = header.integer(5, lane)?;
        if selector == 0 {
            break;
        }
        if selector != SELECTOR {
            continue;
        }
        let address = u16::try_from(header.integer(4, lane)?)
            .map_err(|_| invalid("Fresnel parameter address outside VU memory"))?;
        let (parameter, base, _) = crate::uv_shift::packet_at_with_base(data, offset, address)?
            .ok_or_else(|| invalid("Fresnel shader has no parameter UNPACK"))?;
        let packet = lycoris_formats::vif::unpack(data, parameter)?
            .ok_or_else(|| invalid("Fresnel parameter is not UNPACK"))?;
        if packet.bits != 32 || packet.components != 4 {
            return Err(invalid("Fresnel parameter is not V4-32"));
        }
        let row = usize::from(address - base);
        let bias = f32::from_bits(packet.integer(row, 0)? as u32);
        let squared_scale = f32::from_bits(packet.integer(row, 3)? as u32);
        if !bias.is_finite() || !squared_scale.is_finite() {
            return Err(invalid("nonfinite Fresnel source parameter"));
        }
        result = Some(Fresnel {
            bias,
            squared_scale,
        });
    }
    Ok(result)
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
#[path = "../tests/unit/fresnel_tests.rs"]
mod tests;
