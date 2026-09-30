//! Decoded item parameter table (kind5), indexed 28-byte records.
use std::io;

pub struct ItemParameters<'a> {
    bytes: &'a [u8],
}
#[derive(Clone, Copy)]
pub struct ItemParameter<'a> {
    bytes: &'a [u8; 28],
}

impl<'a> ItemParameters<'a> {
    pub fn parse(bytes: &'a [u8], record_limit: usize) -> io::Result<Self> {
        let records = bytes.len() / 28;
        if records == 0 || records > record_limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "item parameter table holds {records} record(s) in {} bytes; the budget is \
                     {record_limit}",
                    bytes.len()
                ),
            ));
        }
        let bytes = bytes.get(..records * 28).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "item parameter table truncated")
        })?;
        Ok(Self { bytes })
    }
    pub fn record(&self, item: u32) -> io::Result<ItemParameter<'a>> {
        let start = usize::try_from(item)
            .ok()
            .and_then(|item| item.checked_mul(28));
        let bytes = start
            .and_then(|start| {
                start
                    .checked_add(28)
                    .and_then(|end| self.bytes.get(start..end))
            })
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("item parameter {item} outside table"),
                )
            })?;
        Ok(ItemParameter { bytes })
    }
}

impl ItemParameter<'_> {
    pub fn bytes(&self) -> &[u8; 28] {
        self.bytes
    }
    pub fn modeling_value(&self) -> u16 {
        u16::from_le_bytes([self.bytes[0], self.bytes[1]])
    }
    pub fn kind(&self) -> u8 {
        self.bytes[0x14] >> 4
    }
    pub fn equippable(&self) -> bool {
        self.bytes[0x16] & 8 != 0
    }
    pub fn special_effect(&self) -> u16 {
        u16::from_le_bytes([self.bytes[6], self.bytes[7]])
    }
    pub fn effect_parameter(&self) -> u32 {
        u32::from_le_bytes([self.bytes[8], self.bytes[9], self.bytes[10], self.bytes[11]])
    }

    pub fn record_music(&self) -> u16 {
        u16::from_le_bytes([self.bytes[0x18], self.bytes[0x19]])
    }
}

#[cfg(test)]
#[path = "../tests/unit/item_parameters/tests.rs"]
mod tests;
