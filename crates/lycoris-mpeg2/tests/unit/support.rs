//! Builds test bitstreams field by field, MSB first.

#[derive(Default)]
pub struct BitWriter {
    bytes: Vec<u8>,
    used: u32,
}

impl BitWriter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn put(&mut self, value: u32, bits: u32) -> &mut Self {
        for bit in (0..bits).rev() {
            if self.used.is_multiple_of(8) {
                self.bytes.push(0);
            }
            if (value >> bit) & 1 == 1
                && let Some(last) = self.bytes.last_mut()
            {
                *last |= 0x80 >> (self.used % 8);
            }
            self.used += 1;
        }
        self
    }

    pub fn flag(&mut self, value: bool) -> &mut Self {
        self.put(u32::from(value), 1)
    }

    /// The written bits, zero-padded to a byte boundary.
    pub fn bytes(&self) -> Vec<u8> {
        self.bytes.clone()
    }
}

/// `00 00 01 code` followed by `payload`.
pub fn unit(code: u8, payload: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0, 0, 1, code];
    bytes.extend_from_slice(payload);
    bytes
}
