use crate::{kods::Kods, slz, source::AssetSource};
use lycoris_core::DiskIndex;
use std::io;

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TechniqueData {
    /// Matched record byte+4; may be zero wildcard rather than requested class.
    pub weapon_selector: u8,
    pub defaults: [u8; 5],
    pub costs: [u8; 12],
    /// Full decoded packet container; technique name is packet 2*id.
    pub rmf: Vec<u8>,
}
/// Immutable source cache for renderers that are loaded before party selection.
pub struct TechniqueArchive {
    index: Vec<u8>,
    data: Vec<u8>,
}
impl TechniqueArchive {
    pub fn load(source: &dyn AssetSource) -> io::Result<Self> {
        let read = |disk| {
            let bytes = source.size(disk)?;
            if bytes > 16 * 1024 * 1024 {
                return Err(invalid("technique source exceeds budget"));
            }
            source.read_range(disk, 0, bytes)
        };
        Ok(Self {
            index: read(DiskIndex(5))?,
            data: read(DiskIndex(206))?,
        })
    }
    pub fn select(&self, character: u16, style: u8, weapon_class: u8) -> io::Result<TechniqueData> {
        let root = Kods::parse(&self.index, 0)?;
        let at = root
            .internal_address(25)?
            .ok_or_else(|| invalid("missing OtherData directory"))?;
        let directory = Kods::parse(&self.index, at)?;
        let mut selected = None;
        // GetKodsIndexFromAlias(character,0xFFFF,0): first matching alias.
        for slot in 0..directory.count {
            if directory.raw(slot, true)? & 0xffff == u32::from(character) {
                selected = Some(slot);
                break;
            }
        }
        let slot = selected.ok_or_else(|| invalid("missing character technique alias"))?;
        let span = directory
            .external_span(slot, self.data.len() as u64)?
            .ok_or_else(|| invalid("empty character technique source"))?;
        let data = self
            .data
            .get(span.start as usize..span.end as usize)
            .ok_or_else(|| invalid("technique source range invalid"))?;
        TechniqueData::parse(data, character, style, weapon_class)
    }
}
impl TechniqueData {
    pub fn load(
        source: &dyn AssetSource,
        character: u16,
        style: u8,
        weapon_class: u8,
    ) -> io::Result<Self> {
        TechniqueArchive::load(source)?.select(character, style, weapon_class)
    }

    pub fn parse(data: &[u8], character: u16, style: u8, weapon_class: u8) -> io::Result<Self> {
        if data.get(..4) != Some(b"0FDC") || data.len() < 16 {
            return Err(invalid("missing camp technique header"));
        }
        let count = usize::from(u16::from_le_bytes([data[8], data[9]]));
        let mut at = 16usize;
        for _ in 0..count {
            let row = data
                .get(
                    at..at
                        .checked_add(24)
                        .ok_or_else(|| invalid("technique offset overflow"))?,
                )
                .ok_or_else(|| invalid("truncated technique record"))?;
            let stride = usize::from(u16::from_le_bytes([row[22], row[23]]));
            if stride < 24 {
                return Err(invalid("invalid technique stride"));
            }
            let end = at
                .checked_add(stride)
                .filter(|end| *end <= data.len())
                .ok_or_else(|| invalid("technique record exceeds source"))?;
            if u16::from_le_bytes([row[0], row[1]]) == character
                && row[2] == 0
                && (row[3] == 0 || row[3] == style)
                && (row[4] == 0 || row[4] == weapon_class)
            {
                let payload = (at + 24 + 3) & !3;
                let compressed = data
                    .get(payload..end)
                    .ok_or_else(|| invalid("technique message alignment exceeds record"))?;
                let mut decoded = slz::decode_chain(compressed, 4 * 1024 * 1024, 1)?;
                let rmf = decoded
                    .pop()
                    .ok_or_else(|| invalid("empty technique message"))?;
                if !rmf.starts_with(b"RMF1") {
                    return Err(invalid("technique names are not RMF1"));
                }
                return Ok(Self {
                    weapon_selector: row[4],
                    defaults: std::array::from_fn(|index| row[5 + index]),
                    costs: std::array::from_fn(|index| row[10 + index]),
                    rmf,
                });
            }
            at = end;
        }
        Err(invalid(
            "no technique record matches character/style/weapon",
        ))
    }
}

#[cfg(test)]
#[path = "../tests/unit/camp_technique/tests.rs"]
mod tests;
