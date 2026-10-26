use crate::{kods::Kods, slz, source::AssetSource};
use lycoris_core::DiskIndex;
use serde::Serialize;
use std::io;

const GROUPS: [(u32, u32, u32, u32); 5] = [
    (1, 304, 0, 1206),
    (1001, 1176, 1000, 1511),
    (2001, 2250, 2000, 1688),
    (3001, 3186, 3000, 1939),
    (4001, 4299, 4000, 2126),
];
/// LoadCharaParameterData2C2B20 validates kind<8 and loads disk18+kind.
pub fn parameter_file(kind: u32) -> Option<DiskIndex> {
    (kind < 8).then(|| DiskIndex(18 + kind))
}
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Describe a refused kind region using both the archive header and the supplied buffer length. The
/// nine regions cover the whole archive, so the terminator gives the expected archive length. This
/// diagnostic never admits an out-of-bounds span.
fn mismatch(
    error: io::Error,
    entity: u32,
    disk: DiskIndex,
    kind: usize,
    header: &Kods,
    file_bytes: u64,
) -> io::Error {
    let sentinel = if header.width == 2 { 0xffff } else { u32::MAX };
    let tiled = header
        .raw(header.count.saturating_sub(1), false)
        .ok()
        .filter(|&value| value != sentinel)
        .map_or_else(
            || "an unterminated archive".to_owned(),
            |value| format!("a {}-byte archive", u64::from(value) << header.shift),
        );
    io::Error::new(
        error.kind(),
        format!(
            "{error}: kind {kind} of entity {entity}, whose region table tiles {tiled} \
             (disk {}), was walked against a {file_bytes}-byte file",
            disk.0
        ),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct MapFile {
    pub disk: DiskIndex,
    pub bytes: u64,
}

/// GetMapFileNumber2C1340: reject IDs>=1000, add206, require storage length.
/// Missing/empty entries are absent; other source failures retain their error.
pub fn map_file(source: &dyn AssetSource, map: u32) -> io::Result<Option<MapFile>> {
    if map >= 1000 {
        return Ok(None);
    }
    let disk = DiskIndex(map + 206);
    match source.size(disk) {
        Ok(0) => Ok(None),
        Ok(bytes) => Ok(Some(MapFile { disk, bytes })),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct EntityLocation {
    pub disk: DiskIndex,
    pub group: usize,
    pub slot: usize,
}
pub fn entity_lookup(id: u32) -> Option<EntityLocation> {
    GROUPS
        .iter()
        .enumerate()
        .find_map(|(group, &(low, high, bias, base))| {
            (low..=high).contains(&id).then(|| EntityLocation {
                disk: DiskIndex(base + id - bias),
                group,
                slot: (id - bias) as usize,
            })
        })
}
pub fn entity_ids() -> impl Iterator<Item = u32> {
    GROUPS.into_iter().flat_map(|(lo, hi, _, _)| lo..=hi)
}

pub fn entity_for_disk(disk: DiskIndex) -> Option<u32> {
    GROUPS.iter().find_map(|&(low, high, bias, base)| {
        let id = disk.0.checked_sub(base)?.checked_add(bias)?;
        (low..=high).contains(&id).then_some(id)
    })
}
#[derive(Debug, Serialize)]
pub struct Entry {
    pub slot: usize,
    pub offset: u64,
    pub bytes: u64,
}
#[derive(Debug, Serialize)]
pub struct Region {
    pub kind: usize,
    pub offset: u64,
    pub bytes: u64,
    pub entries: Vec<Entry>,
}

/// Preparation-owned index and lazily decoded groups; no file IO during lookup.
pub struct DataCenter {
    index: Vec<u8>,
    groups: [Option<Vec<u8>>; 5],
    limit: usize,
}
impl DataCenter {
    pub fn load(source: &dyn AssetSource, limit: usize) -> io::Result<Self> {
        let size = source.size(DiskIndex(5))?;
        if size > limit as u64 {
            return Err(invalid("datacenter exceeds byte limit"));
        }
        let index = source.read_range(DiskIndex(5), 0, size)?;
        Kods::parse(&index, 0)?;
        Ok(Self {
            index,
            groups: std::array::from_fn(|_| None),
            limit,
        })
    }
    fn group(&mut self, group: usize) -> io::Result<&[u8]> {
        if group >= self.groups.len() {
            return Err(invalid("invalid datacenter group"));
        }
        if self.groups[group].is_none() {
            let offset = Kods::parse(&self.index, 0)?
                .internal_address(group + 2)?
                .ok_or_else(|| invalid("missing datacenter group"))?;
            // Decode the self-sized block, never infer its size from a neighbouring slot.
            let header = slz::Header::parse(&self.index[offset..])?;
            let end = offset
                .checked_add(16)
                .and_then(|n| n.checked_add(header.compressed_size as usize))
                .ok_or_else(|| invalid("datacenter compressed extent overflow"))?;
            let payload = self
                .index
                .get(offset + 16..end)
                .ok_or_else(|| invalid("truncated datacenter group"))?;
            let mut scratch = Vec::new();
            let payload = if header.encrypted {
                scratch
                    .try_reserve_exact(payload.len())
                    .map_err(io::Error::other)?;
                scratch.extend_from_slice(payload);
                slz::decrypt(&mut scratch);
                &scratch
            } else {
                payload
            };
            let decoded =
                slz::decode_payload(payload, header.mode, header.raw_size as usize, self.limit)?;
            Kods::parse(&decoded, 0)?;
            self.groups[group] = Some(decoded);
        }
        self.groups[group]
            .as_deref()
            .ok_or_else(|| invalid("missing decoded group"))
    }
    /// [`Self::regions`] keyed by the disk file, so the entity id and the byte
    /// length can never be taken from two different characters. Use this
    /// wherever the caller starts from a file number; see [`entity_for_disk`].
    pub fn regions_of_disk(&mut self, disk: DiskIndex, file_bytes: u64) -> io::Result<Vec<Region>> {
        let entity = entity_for_disk(disk)
            .ok_or_else(|| invalid("disk file is outside every entity file lookup band"))?;
        self.regions(entity, file_bytes)
    }

    /// Native GetKodsDataAlias (USA0x304CF0): an absent table, slot or second
    /// table has no alias. Lookup uses the retained index only; no file size or
    /// source reads are needed. The caller's loader stores the low 16 bits.
    pub fn file_alias(&mut self, entity: u32, kind: u8, list: u16) -> io::Result<Option<u16>> {
        let location =
            entity_lookup(entity).ok_or_else(|| invalid("entity outside engine ranges"))?;
        if kind >= 9 {
            return Ok(None);
        }
        let blob = self.group(location.group)?;
        let outer = Kods::parse(blob, 0)?;
        let slot = location.slot * 10 + usize::from(kind) + 1;
        if slot >= outer.count {
            return Ok(None);
        }
        let Some(base) = outer.internal_address(slot)? else {
            return Ok(None);
        };
        let entries = Kods::parse(blob, base)?;
        if usize::from(list) >= entries.count || !entries.has_second_table {
            return Ok(None);
        }
        Ok(Some(entries.raw(usize::from(list), true)? as u16))
    }

    /// The nine kind regions of `entity`'s file and the entries
    /// `GetCharacterFileDatas` (USA 0x2A9DD0) can load from each. A kind that
    /// does not fit the file is an error for the whole entity (a wrong
    /// file/entity pairing); one entry the file cannot hold is absent alone.
    pub fn regions(&mut self, entity: u32, file_bytes: u64) -> io::Result<Vec<Region>> {
        let location =
            entity_lookup(entity).ok_or_else(|| invalid("entity outside engine ranges"))?;
        let blob = self.group(location.group)?;
        let outer = Kods::parse(blob, 0)?;
        let slot = location.slot * 10;
        if slot >= outer.count {
            return Ok(Vec::new());
        }
        let Some(base) = outer.internal_address(slot)? else {
            return Ok(Vec::new());
        };
        let header = Kods::parse(blob, base)?;
        if header.count != 10 {
            return Err(invalid(
                "entity region header must have nine kinds and terminator",
            ));
        }
        let mut regions = Vec::new();
        for kind in 0..9 {
            let Some(span) = header.external_span(kind, file_bytes).map_err(|error| {
                mismatch(error, entity, location.disk, kind, &header, file_bytes)
            })?
            else {
                continue;
            };
            let mut entries = Vec::new();
            // `GetCharacterFileIndex` (USA 0x2A9B90) sizes the kind before it
            // looks at the kind's entry table: `GetKodsDataOffset` answers -2
            // for an empty kind (0x304BD8..0x304BE4) and the lookup gives up
            // there (0x2A9D60..0x2A9D74). An empty kind has no loadable entry,
            // whatever table a packer left for it (ReMiX entity 59's kind 5).
            // The entry table itself is `GetKodsAddress`'s answer (0x2A9D94),
            // so a slot past the group table's count, a pointer past the
            // group, or a table `GetKodsDataOffset` refuses (0x304AC4..0x304AF4)
            // leaves this kind without entries and the other kinds untouched.
            if span.start != span.end
                && let Ok(Some(base)) = outer.internal_address(slot + kind + 1)
                && let Ok(entries_header) = Kods::parse(blob, base)
            {
                // `GetCharacterFileDatas` (0x2A9DD0) adds the entry's offset to
                // the kind's (0x2A9E40..0x2A9E58) and bounds neither, so an
                // entry may lie anywhere in the file. One whose end slot is a
                // sentinel or runs backwards (`GetKodsDataOffset` checks
                // neither, 0x304BB0..0x304BB4, and the size wraps), or that
                // ends past the file, reads bytes the file does not hold. That
                // entry alone is absent (ReMiX entity 182's kind 5 ends with a
                // sentinel after its terminator).
                let room = file_bytes.saturating_sub(span.start);
                for entry in 0..entries_header.count.saturating_sub(1) {
                    if let Ok(Some(item)) = entries_header.external_span(entry, room) {
                        entries.push(Entry {
                            slot: entry,
                            offset: span.start + item.start,
                            bytes: item.end - item.start,
                        });
                    }
                }
            }
            regions.push(Region {
                kind,
                offset: span.start,
                bytes: span.end - span.start,
                entries,
            });
        }
        Ok(regions)
    }
}
