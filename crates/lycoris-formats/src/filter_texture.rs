use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Mode {
    DisplaySize,
    Square512,
    HalfHeight512,
}
impl TryFrom<u8> for Mode {
    type Error = io::Error;
    fn try_from(value: u8) -> io::Result<Self> {
        match value {
            0 => Ok(Self::DisplaySize),
            1 => Ok(Self::Square512),
            2 => Ok(Self::HalfHeight512),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unknown filter texture mode",
            )),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Target {
    pub dimensions: [u16; 2],
    pub psm: u8,
    pub allocation_bytes: usize,
}
impl Mode {
    pub fn target(self, display: [i16; 2], max_bytes: usize) -> io::Result<Target> {
        let target = match self {
            Self::DisplaySize => {
                if display.iter().any(|&n| n <= 0) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid filter display dimensions",
                    ));
                }
                let [width, height] = display.map(|n| n as u16);
                let allocation_bytes = usize::from(width)
                    .checked_mul((usize::from(height) + 63) & !63)
                    .and_then(|n| n.checked_mul(2))
                    .ok_or_else(|| io::Error::other("filter allocation overflow"))?;
                Target {
                    dimensions: [width, height],
                    psm: 2,
                    allocation_bytes,
                }
            }
            Self::Square512 => Target {
                dimensions: [512, 512],
                psm: 2,
                allocation_bytes: 0x80000,
            },
            Self::HalfHeight512 => Target {
                dimensions: [512, 256],
                psm: 0,
                allocation_bytes: 0x80000,
            },
        };
        if target.allocation_bytes > max_bytes {
            return Err(io::Error::other("filter target byte budget exceeded"));
        }
        Ok(target)
    }
}
