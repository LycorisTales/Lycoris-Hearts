//! Bounded source preparation for the twelve USA IOP modules in disc file 1.
//!
//! COMPHEADER+0C is a relative delta, as GetCompHeader12C8B0 walks it. IRX
//! .iopmod names identify modules; playback never depends on an extracted file.
use lycoris_core::DiskIndex;
use lycoris_formats::{slz, source::AssetSource};
use std::{io, sync::Arc};

const MODULE_CHAIN_LIMIT: usize = 16 * 1024 * 1024;
const MODULE_COUNT_LIMIT: usize = 12;

pub(super) fn cold_work(
    source: &dyn AssetSource,
    room_table: &[u8],
    secondary: bool,
) -> io::Result<Arc<dyn lycoris_engine::native_sound::NativeSoundWork>> {
    use lycoris_engine::native_sound::{
        NativeSoundBankAdmission, NativeSoundProfile, NativeSoundWork, SOUND_BANK_LIMIT,
    };
    let names = ["Sound_Device_Library", "Csm_", "Csd_", "Csi_"];
    let mut modules = Vec::with_capacity(4);
    for name in names {
        modules.push(
            usa_iop_module(source, name)?
                .ok_or_else(|| invalid("USA native sound module is absent"))?,
        );
    }
    let profile =
        NativeSoundProfile::from_usa(room_table, std::array::from_fn(|i| modules[i].as_slice()))?;
    let work =
        lycoris_audio::native_sound::NativeSoundDriver::new(profile, &modules[0], secondary)?;
    let revision = source.revision()?;
    let size = source.size(DiskIndex(lycoris_formats::seqw::KEEP_SE_DISK))?;
    if size == 0 || size > SOUND_BANK_LIMIT as u64 {
        return Err(invalid(
            "keep SE source extent exceeds native preparation bounds",
        ));
    }
    let bytes: Arc<Vec<u8>> = source
        .read_range(DiskIndex(lycoris_formats::seqw::KEEP_SE_DISK), 0, size)?
        .into();
    if bytes.len() as u64 != size {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "short keep SE source",
        ));
    }
    source.validate_revision(&revision)?;
    work.bind_bank(&NativeSoundBankAdmission {
        slot: 0,
        kind: 5,
        alias: 0,
        content_sha256: lycoris_formats::sac::work::hash(&bytes),
        bytes,
        vocal: None,
        alternate: None,
    })
}

pub fn usa_iop_module(source: &dyn AssetSource, name: &str) -> io::Result<Option<Arc<Vec<u8>>>> {
    if name.len() > 64 || !name.is_ascii() {
        return Err(invalid("IOP module name exceeds its source domain"));
    }
    let revision = source.revision()?;
    let size = source.size(DiskIndex(1))?;
    if size == 0 || size > MODULE_CHAIN_LIMIT as u64 {
        return Err(invalid("IOP module archive exceeds its preparation budget"));
    }
    let encoded = source.read_range(DiskIndex(1), 0, size)?;
    if encoded.len() as u64 != size {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "short IOP module archive",
        ));
    }
    let modules = slz::decode_chain(&encoded, MODULE_CHAIN_LIMIT, MODULE_COUNT_LIMIT)?;
    let mut selected = None;
    for bytes in modules {
        if irx_name(&bytes)? == name {
            if selected.is_some() {
                return Err(invalid("duplicate named IOP module"));
            }
            selected = Some(Arc::new(bytes));
        }
    }
    source.validate_revision(&revision)?;
    Ok(selected)
}

fn irx_name(bytes: &[u8]) -> io::Result<&str> {
    if bytes.get(..4) != Some(b"\x7fELF")
        || bytes.get(4..6) != Some(&[1, 1])
        || half(bytes, 0x10)? != 0xff80
        || half(bytes, 0x12)? != 8
    {
        return Err(invalid("IOP chain member is not a little-endian MIPS IRX"));
    }
    let start = word(bytes, 0x20)? as usize;
    let stride = usize::from(half(bytes, 0x2e)?);
    let count = usize::from(half(bytes, 0x30)?);
    let names = usize::from(half(bytes, 0x32)?);
    if stride < 40 || count == 0 || count > 256 || names >= count {
        return Err(invalid("IRX section table is outside its bounded domain"));
    }
    let table = span(
        bytes,
        start,
        stride
            .checked_mul(count)
            .ok_or_else(|| invalid("IRX table overflow"))?,
    )?;
    let names_row = &table[names * stride..][..stride];
    let strings = span(
        bytes,
        word(names_row, 16)? as usize,
        word(names_row, 20)? as usize,
    )?;
    let mut found = None;
    for row in table.chunks_exact(stride) {
        if c_string(strings, word(row, 0)? as usize)? == ".iopmod" {
            let data = span(bytes, word(row, 16)? as usize, word(row, 20)? as usize)?;
            let name = c_string(data, 26)?;
            if name.len() > 64 || found.is_some() {
                return Err(invalid("IRX module name is invalid or duplicated"));
            }
            found = Some(name);
        }
    }
    found.ok_or_else(|| invalid("IRX has no .iopmod name"))
}

fn span(bytes: &[u8], start: usize, size: usize) -> io::Result<&[u8]> {
    bytes
        .get(
            start
                ..start
                    .checked_add(size)
                    .ok_or_else(|| invalid("IRX span overflow"))?,
        )
        .ok_or_else(|| invalid("IRX span exceeds its source bytes"))
}
fn word(bytes: &[u8], start: usize) -> io::Result<u32> {
    Ok(u32::from_le_bytes(
        span(bytes, start, 4)?.try_into().unwrap(),
    ))
}
fn half(bytes: &[u8], start: usize) -> io::Result<u16> {
    Ok(u16::from_le_bytes(
        span(bytes, start, 2)?.try_into().unwrap(),
    ))
}
fn c_string(bytes: &[u8], start: usize) -> io::Result<&str> {
    let tail = bytes
        .get(start..)
        .ok_or_else(|| invalid("IRX string offset is out of bounds"))?;
    let end = tail
        .iter()
        .position(|byte| *byte == 0)
        .ok_or_else(|| invalid("unterminated IRX string"))?;
    std::str::from_utf8(&tail[..end]).map_err(|_| invalid("IRX string is not UTF-8"))
}
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_irx_offsets_are_bounded_before_name_resolution() {
        let mut bytes = vec![0; 0x40];
        bytes[..6].copy_from_slice(b"\x7fELF\x01\x01");
        bytes[0x10..0x12].copy_from_slice(&0xff80u16.to_le_bytes());
        bytes[0x12..0x14].copy_from_slice(&8u16.to_le_bytes());
        bytes[0x20..0x24].copy_from_slice(&u32::MAX.to_le_bytes());
        bytes[0x2e..0x30].copy_from_slice(&40u16.to_le_bytes());
        bytes[0x30..0x32].copy_from_slice(&2u16.to_le_bytes());
        assert!(irx_name(&bytes).is_err());
        bytes[0x20..0x24].copy_from_slice(&0u32.to_le_bytes());
        bytes[0x30..0x32].copy_from_slice(&257u16.to_le_bytes());
        assert!(irx_name(&bytes).is_err());
    }
}
