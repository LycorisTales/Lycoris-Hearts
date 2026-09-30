//! Disc table of contents. ISO9660 records and every derived byte extent are checked before reading.
use crate::{
    reader::Reader,
    source::{AssetSource, bounded_read},
};
use lycoris_core::DiskIndex;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io,
    path::{Path, PathBuf},
};

pub const SECTOR: u64 = 0x800;
pub const TOC_ENTRIES: usize = 0x1200;
pub const TOC_BYTES: usize = TOC_ENTRIES * 12;
const TOC_SEED: u32 = 0x13578642;
const METADATA_LIMIT: u64 = 16 * 1024 * 1024;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}
fn word(data: &[u8], offset: usize) -> io::Result<u32> {
    Reader::new(data)
        .u32(offset)
        .map_err(|e| invalid(e.to_string()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Extent {
    pub offset: u64,
    pub length: u64,
}
impl Extent {
    fn checked(offset: u64, length: u64, file_size: u64) -> io::Result<Self> {
        if offset.checked_add(length).is_none_or(|end| end > file_size) {
            return Err(invalid("extent exceeds disc image"));
        }
        Ok(Self { offset, length })
    }
}

/// Scramble/unscramble a full TOC. Wrapping is the original 32-bit key arithmetic.
pub fn transform_toc(words: &mut [u32]) -> io::Result<()> {
    if words.len() != TOC_ENTRIES * 3 {
        return Err(invalid("TOC requires three complete parallel arrays"));
    }
    let (lbas, rest) = words.split_at_mut(TOC_ENTRIES);
    let (sizes, ids) = rest.split_at_mut(TOC_ENTRIES);
    let mut key = TOC_SEED;
    for ((lba, size), id) in lbas.iter_mut().zip(sizes).zip(ids) {
        *lba ^= key;
        key ^= key.wrapping_shl(1);
        *size ^= key;
        key ^= !TOC_SEED;
        *id ^= key;
        key ^= key.wrapping_shl(2) ^ TOC_SEED;
    }
    Ok(())
}

pub fn find_toc_lba(elf: &[u8]) -> io::Result<u32> {
    if !elf.starts_with(b"\x7fELF") {
        return Err(invalid("boot executable is not ELF"));
    }
    let mut candidates = BTreeSet::new();
    for (index, bytes) in elf.windows(12).enumerate().step_by(4) {
        if bytes.get(2..4) == Some(&[0x02, 0x3c][..])
            && bytes.get(4..8) == Some(&[0x2d, 0x20, 0x20, 0x02][..])
            && bytes.get(10..12) == Some(&[0x42, 0x34][..])
        {
            let reader = Reader::new(elf);
            let hi = reader.u16(index).map_err(|e| invalid(e.to_string()))?;
            let lo = reader.u16(index + 8).map_err(|e| invalid(e.to_string()))?;
            candidates.insert((u32::from(hi) << 16) | u32::from(lo));
        }
    }
    if candidates.len() != 1 {
        return Err(invalid(format!(
            "expected one TOC LUI/ORI value, found {}",
            candidates.len()
        )));
    }
    candidates
        .into_iter()
        .next()
        .ok_or_else(|| invalid("missing TOC LBA"))
}

fn record_extent(record: &[u8], file_size: u64) -> io::Result<Extent> {
    if record.len() < 34 {
        return Err(invalid("truncated ISO directory record"));
    }
    let lba = word(record, 2)?;
    let length = word(record, 10)?;
    let reader = Reader::new(record);
    let lba_be = u32::from_be_bytes(reader.array(6).map_err(|e| invalid(e.to_string()))?);
    let size_be = u32::from_be_bytes(reader.array(14).map_err(|e| invalid(e.to_string()))?);
    if lba != lba_be || length != size_be {
        return Err(invalid("ISO dual-endian extent fields disagree"));
    }
    if record.get(1) != Some(&0) || record.get(26..28) != Some(&[0, 0][..]) {
        return Err(invalid(
            "extended-attribute/interleaved ISO extent unsupported",
        ));
    }
    Extent::checked(u64::from(lba) * SECTOR, u64::from(length), file_size)
}

pub fn parse_root_directory(data: &[u8], file_size: u64) -> io::Result<BTreeMap<String, Extent>> {
    let mut files = BTreeMap::new();
    let mut pos = 0usize;
    while let Some(&length) = data.get(pos) {
        if length == 0 {
            // Padding ends the sector, not the whole directory.
            pos = (pos / SECTOR as usize + 1) * SECTOR as usize;
            continue;
        }
        if pos % SECTOR as usize + usize::from(length) > SECTOR as usize {
            return Err(invalid("directory record crosses sector"));
        }
        let record = Reader::new(data)
            .bytes(pos, usize::from(length))
            .map_err(|e| invalid(e.to_string()))?;
        let extent = record_extent(record, file_size)?;
        let name_len = usize::from(
            *record
                .get(32)
                .ok_or_else(|| invalid("missing filename length"))?,
        );
        let raw = Reader::new(record)
            .bytes(33, name_len)
            .map_err(|e| invalid(e.to_string()))?;
        let flags = *record
            .get(25)
            .ok_or_else(|| invalid("missing record flags"))?;
        if flags & 0x80 != 0 {
            return Err(invalid("multi-extent ISO file unsupported"));
        }
        if raw != [0] && raw != [1] && flags & 2 == 0 {
            if !raw.is_ascii() || raw.is_empty() {
                return Err(invalid("invalid ISO filename"));
            }
            let name = std::str::from_utf8(raw)
                .map_err(|e| invalid(e.to_string()))?
                .split(';')
                .next()
                .ok_or_else(|| invalid("missing ISO filename"))?
                .to_ascii_uppercase();
            if files.insert(name.clone(), extent).is_some() {
                return Err(invalid(format!("duplicate ISO filename {name}")));
            }
        }
        pos += usize::from(length);
    }
    Ok(files)
}

pub struct IsoSource {
    opened_revision: crate::revision::FileRevision,
    path: PathBuf,
    entries: BTreeMap<DiskIndex, Extent>,
    pub root_files: BTreeMap<String, Extent>,
    pub toc_lba: u32,
    pub toc: Vec<TocEntry>,
    read_limit: u64,
}

/// Preserve all three decoded arrays, including empty slots and logical IDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TocEntry {
    pub index: DiskIndex,
    pub lba: u32,
    pub sectors: u32,
    pub logical_id: u32,
}
impl IsoSource {
    pub fn open(path: &Path, read_limit: u64) -> io::Result<Self> {
        let opened_revision = crate::revision::FileRevision::capture(path)?;
        let path = opened_revision.path.as_path();
        let file_size = File::open(path)?.metadata()?.len();
        let read = |offset, length| bounded_read(File::open(path)?, offset, length, METADATA_LIMIT);
        let pvd = read(16 * SECTOR, SECTOR)?;
        if pvd.get(..7) != Some(&[1, b'C', b'D', b'0', b'0', b'1', 1][..]) {
            return Err(invalid("not an ISO9660 primary volume"));
        }
        let rec_len = usize::from(
            *pvd.get(0x9c)
                .ok_or_else(|| invalid("missing root record"))?,
        );
        let record = Reader::new(&pvd)
            .bytes(0x9c, rec_len)
            .map_err(|e| invalid(e.to_string()))?;
        let root = record_extent(record, file_size)?;
        let root_files = parse_root_directory(&read(root.offset, root.length)?, file_size)?;
        let executables: Vec<_> = root_files
            .iter()
            .filter(|(name, _)| name.starts_with("SLUS_") || name.starts_with("SLPM_"))
            .collect();
        let [(_, executable)] = executables.as_slice() else {
            return Err(invalid("expected one SLUS/SLPM boot executable"));
        };
        let toc_lba = find_toc_lba(&read(executable.offset, executable.length)?)?;
        let toc_extent = Extent::checked(u64::from(toc_lba) * SECTOR, TOC_BYTES as u64, file_size)?;
        let raw = read(toc_extent.offset, toc_extent.length)?;
        let mut words: Vec<u32> = raw
            .as_chunks::<4>()
            .0
            .iter()
            .map(|bytes| u32::from_le_bytes(*bytes))
            .collect();
        transform_toc(&mut words)?;
        let (lbas, rest) = words.split_at(TOC_ENTRIES);
        let (sizes, ids) = rest.split_at(TOC_ENTRIES);
        let mut toc = Vec::with_capacity(TOC_ENTRIES);
        let mut entries = BTreeMap::new();
        for (index, (&lba, &sectors)) in lbas.iter().zip(sizes).enumerate() {
            toc.push(TocEntry {
                index: DiskIndex(index as u32),
                lba,
                sectors,
                logical_id: *ids
                    .get(index)
                    .ok_or_else(|| invalid("incomplete TOC IDs"))?,
            });
            if index == 0 || sectors == 0 || lba == u32::MAX {
                continue;
            }
            let extent = Extent::checked(
                u64::from(lba) * SECTOR,
                u64::from(sectors) * SECTOR,
                file_size,
            )
            .map_err(|e| invalid(format!("TOC index {index}: {e}")))?;
            entries.insert(DiskIndex(index as u32), extent);
        }
        // Unlike legacy indices(), enumeration includes the readable synthesized TOC.
        entries.insert(DiskIndex(0), toc_extent);
        opened_revision.validate()?;
        Ok(Self {
            path: path.to_owned(),
            opened_revision,
            entries,
            root_files,
            toc_lba,
            toc,
            read_limit,
        })
    }
    fn extent(&self, index: DiskIndex) -> io::Result<Extent> {
        self.entries.get(&index).copied().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("disk index {} missing", index.0),
            )
        })
    }
}
impl AssetSource for IsoSource {
    fn revision(&self) -> io::Result<crate::revision::SourceRevision> {
        // An old TOC must never be relabelled with a new image revision.
        self.opened_revision.validate()?;
        Ok(crate::revision::SourceRevision::Iso(
            self.opened_revision.clone(),
        ))
    }
    fn boot_names(&self) -> Vec<String> {
        self.root_files.keys().cloned().collect()
    }
    fn system_cnf(&self) -> io::Result<Option<Vec<u8>>> {
        self.root_files
            .get("SYSTEM.CNF")
            .map(|extent| {
                bounded_read(
                    File::open(&self.path)?,
                    extent.offset,
                    extent.length,
                    METADATA_LIMIT,
                )
            })
            .transpose()
    }
    fn indices(&self) -> Vec<DiskIndex> {
        self.entries.keys().copied().collect()
    }
    fn size(&self, index: DiskIndex) -> io::Result<u64> {
        Ok(self.extent(index)?.length)
    }
    fn read_range(&self, index: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        let extent = self.extent(index)?;
        if offset
            .checked_add(length)
            .is_none_or(|end| end > extent.length)
        {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "range exceeds indexed disc file",
            ));
        }
        let absolute = extent
            .offset
            .checked_add(offset)
            .ok_or_else(|| invalid("disc offset overflow"))?;
        bounded_read(File::open(&self.path)?, absolute, length, self.read_limit)
    }
}
