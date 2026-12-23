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
/// Character parameter kinds below 8 load disc file 18 + kind.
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

/// Map files: reject IDs >= 1000, add 206, require a storage length.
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
/// Equipment entities a mod adds past the disc's band: each is one model
/// (`#0.1`) served as a file of its own at [`added_equipment_disk`].
pub const ADDED_EQUIPMENT_FIRST: u32 = 3187;
pub const ADDED_EQUIPMENT_LAST: u32 = 3299;
/// Added equipment files sit far past every disc file number.
pub const ADDED_EQUIPMENT_DISK_BASE: u32 = 100_000;

/// The file an added equipment entity's model is served as.
pub fn added_equipment_disk(id: u32) -> Option<DiskIndex> {
    (ADDED_EQUIPMENT_FIRST..=ADDED_EQUIPMENT_LAST)
        .contains(&id)
        .then(|| DiskIndex(ADDED_EQUIPMENT_DISK_BASE + id))
}

/// The added equipment entity served as `disk`.
pub fn added_equipment_entity(disk: DiskIndex) -> Option<u32> {
    let id = disk.0.checked_sub(ADDED_EQUIPMENT_DISK_BASE)?;
    (ADDED_EQUIPMENT_FIRST..=ADDED_EQUIPMENT_LAST)
        .contains(&id)
        .then_some(id)
}

/// An added equipment file's regions: its whole bytes are model entry 1.
fn added_equipment_regions(file_bytes: u64) -> Vec<Region> {
    if file_bytes == 0 {
        return Vec::new();
    }
    vec![Region {
        kind: 0,
        offset: 0,
        bytes: file_bytes,
        entries: vec![Entry {
            slot: 1,
            offset: 0,
            bytes: file_bytes,
        }],
    }]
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
    GROUPS
        .iter()
        .find_map(|&(low, high, bias, base)| {
            let id = disk.0.checked_sub(base)?.checked_add(bias)?;
            (low..=high).contains(&id).then_some(id)
        })
        .or_else(|| added_equipment_entity(disk))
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

    /// An entry's file alias: an absent table, slot or second table has no
    /// alias. Lookup uses the stored index only; no file size or
    /// source reads are needed. The caller's loader stores the low 16 bits.
    pub fn file_alias(&mut self, entity: u32, kind: u8, list: u16) -> io::Result<Option<u16>> {
        if added_equipment_disk(entity).is_some() {
            return Ok(None);
        }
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

    /// The nine kind regions of `entity`'s file and the entries the
    /// character loader can load from each. A kind that
    /// does not fit the file is an error for the whole entity (a wrong
    /// file/entity pairing); one entry the file cannot hold is absent alone.
    pub fn regions(&mut self, entity: u32, file_bytes: u64) -> io::Result<Vec<Region>> {
        if added_equipment_disk(entity).is_some() {
            return Ok(added_equipment_regions(file_bytes));
        }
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
            // The kind is sized before its entry table is looked at, and an
            // empty kind ends the lookup: it has no loadable entry, whatever
            // table a packer left for it. A slot
            // past the group table's count, a pointer past the group, or a
            // refused table leaves this kind without entries and the other
            // kinds untouched.
            if span.start != span.end
                && let Ok(Some(base)) = outer.internal_address(slot + kind + 1)
                && let Ok(entries_header) = Kods::parse(blob, base)
            {
                // The entry's offset is added to the kind's and neither is
                // bounded, so an entry may lie anywhere in the file. One whose
                // end slot is a sentinel or runs backwards (the size wraps), or
                // that ends past the file, reads bytes the file does not hold.
                // That entry alone is absent (a modded kind can end with a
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
