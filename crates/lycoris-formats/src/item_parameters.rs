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

/// The disc file holding the item parameter table (parameter kind 5).
pub const ITEM_PARAMETER_DISK: u32 = crate::catalog::PARAMETER_BASE + 5;
/// Bytes per item record.
pub const RECORD_BYTES: usize = 28;

/// A named field of an item record, as the readers above decode it: byte
/// offset, width in bytes, and for a bit field its shift and bit count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemField {
    pub name: &'static str,
    pub offset: usize,
    pub width: usize,
    /// `(shift, bits)` inside the stored value, for a field narrower than it.
    pub bits: Option<(u32, u32)>,
}

/// The fields a mod can name (`[[patch]] field = ...`).
pub const ITEM_FIELDS: [ItemField; 6] = [
    ItemField {
        name: "model",
        offset: 0x00,
        width: 2,
        bits: None,
    },
    ItemField {
        name: "special_effect",
        offset: 0x06,
        width: 2,
        bits: None,
    },
    ItemField {
        name: "effect_parameter",
        offset: 0x08,
        width: 4,
        bits: None,
    },
    ItemField {
        name: "kind",
        offset: 0x14,
        width: 1,
        bits: Some((4, 4)),
    },
    ItemField {
        name: "equippable",
        offset: 0x16,
        width: 1,
        bits: Some((3, 1)),
    },
    ItemField {
        name: "record_music",
        offset: 0x18,
        width: 2,
        bits: None,
    },
];

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

/// Write `value` into `width` little-endian bytes at `at` of item `record`
/// in the decoded `table`; with `bits`, only those bits of the stored value
/// change. Refuses a record outside the table, an offset past the record, and
/// a value the field cannot hold.
pub fn write_field(
    table: &mut [u8],
    record: u32,
    at: usize,
    width: usize,
    bits: Option<(u32, u32)>,
    value: u32,
) -> io::Result<()> {
    if !matches!(width, 1 | 2 | 4) || at.checked_add(width).is_none_or(|end| end > RECORD_BYTES) {
        return Err(invalid(format!(
            "bytes {at}..{} are not inside a {RECORD_BYTES}-byte item record",
            at + width
        )));
    }
    let start = usize::try_from(record)
        .ok()
        .and_then(|record| record.checked_mul(RECORD_BYTES))
        .filter(|start| start + RECORD_BYTES <= table.len())
        .ok_or_else(|| {
            invalid(format!(
                "item {record} is outside the table ({} items)",
                table.len() / RECORD_BYTES
            ))
        })?;
    let slot = &mut table[start + at..start + at + width];
    let mut stored = 0u32;
    for (index, byte) in slot.iter().enumerate() {
        stored |= u32::from(*byte) << (8 * index);
    }
    let limit = |bits: u32| {
        if bits >= 32 {
            u32::MAX
        } else {
            (1u32 << bits) - 1
        }
    };
    let updated = match bits {
        None => {
            if value > limit(8 * width as u32) {
                return Err(invalid(format!("{value} does not fit {width} byte(s)")));
            }
            value
        }
        Some((shift, count)) => {
            let mask = limit(count);
            if value > mask {
                return Err(invalid(format!("{value} does not fit {count} bit(s)")));
            }
            (stored & !(mask << shift)) | (value << shift)
        }
    };
    for (index, byte) in slot.iter_mut().enumerate() {
        *byte = (updated >> (8 * index)) as u8;
    }
    Ok(())
}

/// Set the named field of item `record` (see [`ITEM_FIELDS`]).
pub fn set_field(table: &mut [u8], record: u32, field: &str, value: u32) -> io::Result<()> {
    let field = ITEM_FIELDS
        .iter()
        .find(|known| known.name == field)
        .ok_or_else(|| {
            invalid(format!(
                "`{field}` is not an item field; the named fields are {}",
                ITEM_FIELDS.map(|known| known.name).join(", ")
            ))
        })?;
    write_field(table, record, field.offset, field.width, field.bits, value)
}
