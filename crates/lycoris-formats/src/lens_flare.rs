//! FSS node type 0x16: a lens flare and its ghost / streak elements.
//!
//! The node's referenced segment, after its 16-byte chain header, holds the flare and one
//! element record per ghost or streak: circle ghost, ring ghost, iris ghost and flare streaks
//! (record types 0..3).
use crate::reader::Reader;
use std::io;

/// Node type 0x1E is a box constraint, not a flare.
pub const NODE_LENS_FLARE: u8 = 0x16;

/// A flare element keeps 17 floats per streak: the base angle, then eight
/// lengths and eight widths. A larger ray count would write one streak's
/// lengths over its own widths.
pub const MAX_FLARE_RAYS: i32 = 8;

fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LensFlare {
    /// Payload `+0x04`, R in the low byte.
    pub colour: u32,
    /// Payload `+0x08`.
    pub intensity: f32,
    /// Payload `+0x0E != 0`. Nothing reads it.
    pub flag_23c: bool,
    /// Payload `+0x0F == 0`: the full-screen wash.
    pub screen_wash: bool,
    pub elements: Vec<Element>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Element {
    /// Record `+4`: 0 at the light, 1 at the screen centre.
    pub position: f32,
    /// Record `+8`, the alpha scale.
    pub alpha: f32,
    pub shape: Shape,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Shape {
    /// Record type 0, 0x28 bytes.
    Circle {
        /// Record `+0xC..+0x18`: centre, rim, mid band and outer edge.
        colours: [u32; 4],
        /// Record `+0x1C`.
        radius: f32,
        /// Record `+0x20`, the first band.
        inner_width: f32,
        /// Record `+0x24`, the band fading to alpha zero.
        outer_width: f32,
    },
    /// Record type 1, 0x34 bytes.
    Ring {
        /// Record `+0xC..+0x1C`, one per band edge.
        colours: [u32; 5],
        /// Record `+0x20`.
        hole: f32,
        /// Record `+0x24..+0x30`.
        widths: [f32; 4],
    },
    /// Record type 2, 0x1C bytes.
    Iris {
        /// Record `+0xC`.
        colour: u32,
        /// Record `+0x10`, signed: `sides + 1 <= 0` draws nothing.
        sides: i32,
        /// Record `+0x14`.
        radius: f32,
        /// Record `+0x18`.
        soft: f32,
    },
    /// Record type 3, 0x38 bytes.
    Flare(FlareShape),
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FlareShape {
    /// Record `+0xC`.
    pub centre: u32,
    /// Record `+0x10`.
    pub edge: u32,
    /// Record `+0x14`.
    pub streaks: i32,
    /// Record `+0x18`.
    pub rays: i32,
    /// Record `+0x1C`, `+0x20`.
    pub length: [f32; 2],
    /// Record `+0x28`, `+0x2C`.
    pub width: [f32; 2],
    /// Record `+0x24`.
    pub length_jitter: f32,
    /// Record `+0x30`.
    pub width_jitter: f32,
    /// Record `+0x34`.
    pub step: f32,
}

/// Parse the referenced segment's payload, the chain header already removed.
pub fn parse(payload: &[u8]) -> io::Result<LensFlare> {
    let reader = Reader::new(payload);
    let word = |offset: usize| reader.u32(offset).map_err(invalid);
    let float = |offset: usize| word(offset).map(f32::from_bits);
    let byte = |offset: usize| {
        payload
            .get(offset)
            .copied()
            .ok_or_else(|| invalid("lens flare payload truncated"))
    };
    let count = reader.u16(0x0C).map_err(invalid)?;
    let mut elements = Vec::new();
    elements
        .try_reserve_exact(usize::from(count))
        .map_err(io::Error::other)?;
    let mut cursor = 0x10usize;
    for _ in 0..count {
        let at = |offset: usize| cursor + offset;
        let position = float(at(4))?;
        let alpha = float(at(8))?;
        let (shape, size) = match word(cursor)? {
            0 => (
                Shape::Circle {
                    colours: [
                        word(at(0xC))?,
                        word(at(0x10))?,
                        word(at(0x14))?,
                        word(at(0x18))?,
                    ],
                    radius: float(at(0x1C))?,
                    inner_width: float(at(0x20))?,
                    outer_width: float(at(0x24))?,
                },
                0x28,
            ),
            1 => (
                Shape::Ring {
                    colours: [
                        word(at(0xC))?,
                        word(at(0x10))?,
                        word(at(0x14))?,
                        word(at(0x18))?,
                        word(at(0x1C))?,
                    ],
                    hole: float(at(0x20))?,
                    widths: [
                        float(at(0x24))?,
                        float(at(0x28))?,
                        float(at(0x2C))?,
                        float(at(0x30))?,
                    ],
                },
                0x34,
            ),
            2 => (
                Shape::Iris {
                    colour: word(at(0xC))?,
                    sides: word(at(0x10))? as i32,
                    radius: float(at(0x14))?,
                    soft: float(at(0x18))?,
                },
                0x1C,
            ),
            3 => {
                let rays = word(at(0x18))? as i32;
                if rays > MAX_FLARE_RAYS {
                    return Err(invalid(
                        "lens flare streak has more rays than the flare's 17-float record holds",
                    ));
                }
                (
                    Shape::Flare(FlareShape {
                        centre: word(at(0xC))?,
                        edge: word(at(0x10))?,
                        streaks: word(at(0x14))? as i32,
                        rays,
                        length: [float(at(0x1C))?, float(at(0x20))?],
                        width: [float(at(0x28))?, float(at(0x2C))?],
                        length_jitter: float(at(0x24))?,
                        width_jitter: float(at(0x30))?,
                        step: float(at(0x34))?,
                    }),
                    0x38,
                )
            }
            // An unknown type builds no element and does not advance the
            // record cursor, then appends whatever element the previous
            // record left behind: not a layout that can be reproduced.
            _ => return Err(invalid("lens flare element type is not 0..3")),
        };
        elements.push(Element {
            position,
            alpha,
            shape,
        });
        cursor = cursor
            .checked_add(size)
            .ok_or_else(|| invalid("lens flare element offset overflow"))?;
    }
    Ok(LensFlare {
        colour: word(4)?,
        intensity: float(8)?,
        flag_23c: byte(0x0E)? != 0,
        screen_wash: byte(0x0F)? == 0,
        elements,
    })
}

#[cfg(test)]
#[path = "../tests/unit/lens_flare/tests.rs"]
mod tests;
