use lycoris_core::digest::Digest;
use lycoris_formats::kods::Kods;
use std::{io, sync::Arc};

pub const ROWS: usize = 8;
const DISK_OFFSET: u32 = 2425;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LoadRefusal {
    RowOutOfRange,
    ZeroFile,
    MissingSource,
    AdmissionDisabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LoadResult {
    Refused(LoadRefusal),
    AlreadySelected,
    Started { generation: u64, disk: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Completion {
    Installed,
    Stale,
}

/// File-object state visible to native status and alias consumers.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Row {
    Empty,

    Loading {
        file: u16,
        disk: u32,
        expected_bytes: u64,
        generation: u64,
    },

    Ready {
        file: u16,
        disk: u32,
        generation: u64,
        #[serde_as(as = "crate::snapshot::SharedBytes")]
        bytes: Arc<[u8]>,
        digest: [u8; 32],
    },
}

impl Row {
    pub fn disk(&self) -> Option<u32> {
        match self {
            Self::Empty => None,
            Self::Loading { disk, .. } | Self::Ready { disk, .. } => Some(*disk),
        }
    }

    pub fn load_status(&self) -> u16 {
        match self {
            Self::Empty => 0,
            Self::Loading { .. } => 2,
            Self::Ready { .. } => 4,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PackingFiles {
    rows: [Row; ROWS],
    next_generation: u64,
}

/// Mod feature `kh2-combo`: the character whose field and battle motion sets
/// the mod extends, so they come from its character file and never from a
/// packing file's unmodified copy (`u32::MAX`: none). Set when the mods load,
/// before any session builds its world.
static UNPACKED_MOTIONS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);

/// Sets the character whose motion sets skip packing files.
pub fn set_unpacked_motions(character: Option<u16>) {
    UNPACKED_MOTIONS.store(
        character.map_or(u32::MAX, u32::from),
        std::sync::atomic::Ordering::Relaxed,
    );
}

pub(crate) fn unpacked_motions() -> Option<u16> {
    u16::try_from(UNPACKED_MOTIONS.load(std::sync::atomic::Ordering::Relaxed)).ok()
}

impl Default for PackingFiles {
    fn default() -> Self {
        Self {
            rows: std::array::from_fn(|_| Row::Empty),
            next_generation: 1,
        }
    }
}

impl PackingFiles {
    pub fn rows(&self) -> &[Row; ROWS] {
        &self.rows
    }

    /// Compare only selection metadata and the digest of ready source bytes.
    /// Provider synchronization calls this every Run; comparing Arc payloads
    /// would reread every multi-megabyte packing file each time.
    pub fn same_selection(&self, other: &Self) -> bool {
        self.rows
            .iter()
            .zip(&other.rows)
            .all(|(a, b)| match (a, b) {
                (Row::Empty, Row::Empty) => true,
                (
                    Row::Loading {
                        file: af,
                        disk: ad,
                        expected_bytes: al,
                        generation: ag,
                    },
                    Row::Loading {
                        file: bf,
                        disk: bd,
                        expected_bytes: bl,
                        generation: bg,
                    },
                ) => (af, ad, al, ag) == (bf, bd, bl, bg),
                (
                    Row::Ready {
                        file: af,
                        disk: ad,
                        generation: ag,
                        digest: ah,
                        ..
                    },
                    Row::Ready {
                        file: bf,
                        disk: bd,
                        generation: bg,
                        digest: bh,
                        ..
                    },
                ) => (af, ad, ag, ah) == (bf, bd, bg, bh),
                _ => false,
            })
    }

    /// Accepts loads in the game's order. `source_bytes` is the actual disk
    /// length, `None` when absent; zero length is also refused. The caller
    /// obtains that fact from a source or prepared cache, never a guessed
    /// duration. The global memory-manager permission bit is an explicit input.
    pub fn load(
        &mut self,
        row: usize,
        file: u16,
        source_bytes: Option<u64>,
        admission_enabled: bool,
    ) -> LoadResult {
        let Some(current) = self.rows.get(row) else {
            return LoadResult::Refused(LoadRefusal::RowOutOfRange);
        };
        if file == 0 {
            return LoadResult::Refused(LoadRefusal::ZeroFile);
        }
        let Some(expected_bytes) = source_bytes.filter(|length| *length != 0) else {
            return LoadResult::Refused(LoadRefusal::MissingSource);
        };
        let disk = DISK_OFFSET + u32::from(file);
        if current.disk() == Some(disk) {
            return LoadResult::AlreadySelected;
        }
        if !admission_enabled {
            return LoadResult::Refused(LoadRefusal::AdmissionDisabled);
        }
        let generation = self.next_generation;
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        self.rows[row] = Row::Loading {
            file,
            disk,
            expected_bytes,
            generation,
        };
        LoadResult::Started { generation, disk }
    }

    /// A source-backed completion belongs to precisely one row generation.
    /// Replacement and release invalidate an older callback. Byte count is
    /// checked because a short host read must not become a ready native file.
    pub fn complete(
        &mut self,
        row: usize,
        generation: u64,
        bytes: Arc<[u8]>,
    ) -> io::Result<Completion> {
        let Some(slot) = self.rows.get_mut(row) else {
            return Ok(Completion::Stale);
        };
        let Row::Loading {
            file,
            disk,
            expected_bytes,
            generation: pending,
        } = slot
        else {
            return Ok(Completion::Stale);
        };
        if *pending != generation {
            return Ok(Completion::Stale);
        }
        if bytes.len() as u64 != *expected_bytes {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "packing read length differs from source length",
            ));
        }
        let mut hasher = Digest::new();
        hasher.update(&bytes);
        let digest = hasher.finish();
        // The loading service read this whole disc file.
        lycoris_core::snapshot::disc::note(
            &bytes,
            lycoris_core::snapshot::disc::DiscKey::Range {
                disk: *disk,
                offset: 0,
                length: *expected_bytes,
            },
        );
        *slot = Row::Ready {
            file: *file,
            disk: *disk,
            generation,
            bytes,
            digest,
        };
        Ok(Completion::Installed)
    }

    pub fn release(&mut self, row: usize) -> bool {
        let Some(slot) = self.rows.get_mut(row) else {
            return false;
        };
        *slot = Row::Empty;
        true
    }

    pub fn load_status(&self, row: i32) -> u16 {
        if row < 0 {
            self.rows
                .iter()
                .fold(0, |status, row| status | row.load_status())
        } else {
            self.rows.get(row as usize).map_or(0, Row::load_status)
        }
    }

    /// In row order, the source reads still owed. A completion is accepted
    /// only when its generation still names the same row request.
    pub fn pending(&self) -> impl Iterator<Item = (usize, u16, u32, u64)> + '_ {
        self.rows.iter().enumerate().filter_map(|(row, state)| {
            if let Row::Loading {
                file,
                disk,
                generation,
                ..
            } = state
            {
                Some((row, *file, *disk, *generation))
            } else {
                None
            }
        })
    }

    pub fn retained_bytes(&self) -> usize {
        self.rows
            .iter()
            .map(|row| match row {
                Row::Ready { bytes, .. } => bytes.len(),
                _ => 0,
            })
            .sum::<usize>()
    }

    pub fn is_pristine(&self) -> bool {
        self.next_generation == 1 && self.rows.iter().all(|row| matches!(row, Row::Empty))
    }

    /// Archive bytes enter through their stored digest. Snapshot hashing
    /// never rereads a multi-megabyte source file each Run.
    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        word(self.next_generation as u32);
        word((self.next_generation >> 32) as u32);
        for row in &self.rows {
            match row {
                Row::Empty => word(0),
                Row::Loading {
                    file,
                    disk,
                    expected_bytes,
                    generation,
                } => {
                    word(2);
                    word(u32::from(*file));
                    word(*disk);
                    word(*expected_bytes as u32);
                    word((*expected_bytes >> 32) as u32);
                    word(*generation as u32);
                    word((*generation >> 32) as u32);
                }
                Row::Ready {
                    file,
                    disk,
                    generation,
                    bytes,
                    digest,
                } => {
                    word(4);
                    word(u32::from(*file));
                    word(*disk);
                    word(*generation as u32);
                    word((*generation >> 32) as u32);
                    word(bytes.len() as u32);
                    for chunk in digest.chunks_exact(4) {
                        word(u32::from_le_bytes(chunk.try_into().unwrap_or_default()));
                    }
                }
            }
        }
    }

    /// Search ready rows in order. The first exact match in the outer Kods
    /// alias table selects the bytes at `offset[i]..offset[i+1]`.
    /// `Ok(None)` permits a direct character-file lookup. Malformed bytes
    /// in a selected member are an error.
    pub fn character_member(
        &self,
        character: u16,
        category: u8,
        variant: u8,
    ) -> io::Result<Option<Arc<[u8]>>> {
        if unpacked_motions() == Some(character) && matches!(category & 15, 1 | 3) {
            return Ok(None);
        }
        let alias =
            (u32::from(category & 15) << 28) | (u32::from(variant) << 16) | u32::from(character);
        for row in &self.rows {
            let Row::Ready { bytes, .. } = row else {
                continue;
            };
            let kods = Kods::parse(bytes, 0)?;
            if !kods.has_second_table {
                continue;
            }
            for index in 0..kods.count.saturating_sub(1) {
                if kods.raw(index, true)? != alias {
                    continue;
                }
                let start = member_offset(&kods, index, bytes.len())?;
                let end = member_offset(&kods, index + 1, bytes.len())?;
                if end < start {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "packing member offsets descend",
                    ));
                }
                let member: Arc<[u8]> = Arc::from(&bytes[start..end]);
                if let Some(parent) = lycoris_core::snapshot::disc::key_of(bytes) {
                    lycoris_core::snapshot::disc::note(
                        &member,
                        lycoris_core::snapshot::disc::DiscKey::Slice {
                            parent: Box::new(parent),
                            start: start as u64,
                            length: (end - start) as u64,
                        },
                    );
                }
                return Ok(Some(member));
            }
        }
        Ok(None)
    }
}

fn member_offset(kods: &Kods<'_>, index: usize, byte_len: usize) -> io::Result<usize> {
    let raw = kods.raw(index, false)?;
    let offset = (u64::try_from(kods.payload_offset).map_err(io::Error::other)?)
        .checked_add(u64::from(raw) << kods.shift)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "packing offset overflow"))?;
    let offset = usize::try_from(offset).map_err(io::Error::other)?;
    if offset > byte_len {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "packing offset outside file",
        ));
    }
    Ok(offset)
}
