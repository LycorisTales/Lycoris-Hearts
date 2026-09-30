use lycoris_formats::item_parameters::ItemParameters;
use std::io;

pub fn read(
    table: &ItemParameters<'_>,
    item: u32,
    code: u32,
    config_flag_dc: bool,
) -> io::Result<u32> {
    match code {
        0..=5 => {
            let record = table.record(item)?;
            let bytes = record.bytes();
            Ok(match code {
                // _000: lbu +0x14; the top nibble is the item kind.
                0 => u32::from(bytes[0x14] >> 4),
                // _001: byte +0x16, bit 3.
                1 => u32::from((bytes[0x16] >> 3) & 1),
                // _002: byte +0x15, bit 1 normally, bit 2 when flag 0xDC is set.
                2 => u32::from((bytes[0x15] >> (1 + u32::from(config_flag_dc))) & 1),
                // _003: byte +0x15, bit 7.
                3 => u32::from(bytes[0x15] >> 7),
                // _004: byte +0x15, bit 0 (the special inventory bank).
                4 => u32::from(bytes[0x15] & 1),
                // _005: only kind 1 has this four-bit field at +0x18 bits 7..10.
                // Other present kinds return -1; missing table returns zero.
                5 if bytes[0x14] >> 4 == 1 => {
                    u32::from((u16::from_le_bytes([bytes[0x18], bytes[0x19]]) >> 7) & 0xf)
                }
                5 => u32::MAX,
                _ => unreachable!(),
            })
        }
        // _006 is the resolved number and dispatch >=7 returns zero before a
        // table read. Keeping these here makes the native boundary explicit.
        6 => Ok(item),
        _ => Ok(0),
    }
}

/// Native null-provider behavior, separate from a present table with an
/// invalid item number. Hosts without a data owner should retain their gap.
pub fn read_with_table(
    table: Option<&ItemParameters<'_>>,
    item: u32,
    code: u32,
    config_flag_dc: bool,
) -> io::Result<u32> {
    match table {
        Some(table) => read(table, item, code, config_flag_dc),
        None => Ok(if code == 6 { item } else { 0 }),
    }
}
