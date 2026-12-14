use lycoris_core::{digest::Digest, snapshot::disc};
use lycoris_formats::{kods::Kods, slz};
use std::{
    collections::{BTreeMap, HashSet},
    io,
    sync::Arc,
};

pub const ACTION_KIND: u8 = 7;
pub const ALGORITHM_KIND: u8 = 8;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct CharacterFileKey {
    pub character: u16,
    pub kind: u8,
    pub list: u16,
}

impl CharacterFileKey {
    pub const fn action(character: u16, list: u16) -> Self {
        Self {
            character,
            kind: ACTION_KIND,
            list,
        }
    }

    pub const fn algorithm(character: u16, list: u16) -> Self {
        Self {
            character,
            kind: ALGORITHM_KIND,
            list,
        }
    }
}

/// Metadata resolved before a new node's packing lookup. The direct disk
/// region is still required when a matching packed member will supply bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SourceSpan {
    pub disk: u32,
    pub offset: u64,
    pub length: u64,
}

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PendingSource {
    Packed {
        span: SourceSpan,
        #[serde_as(as = "crate::snapshot::SharedBytes")]
        bytes: Arc<[u8]>,
        digest: [u8; 32],
    },
    Direct {
        span: SourceSpan,
    },
}

impl PendingSource {
    pub fn span(&self) -> SourceSpan {
        match self {
            Self::Packed { span, .. } | Self::Direct { span } => *span,
        }
    }

    pub fn packed_bytes(&self) -> Option<Arc<[u8]>> {
        match self {
            Self::Packed { bytes, .. } => Some(Arc::clone(bytes)),
            Self::Direct { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PendingFile {
    pub key: CharacterFileKey,
    pub incarnation: u64,
    pub source: PendingSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LoadRefusal {
    InvalidKind,
    MissingSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LoadResult {
    Refused(LoadRefusal),
    Joined {
        incarnation: u64,
        ready: bool,
        references: u32,
    },
    Started {
        incarnation: u64,
    },
}

impl LoadResult {
    pub fn incarnation(self) -> Option<u64> {
        match self {
            Self::Refused(_) => None,
            Self::Joined { incarnation, .. } | Self::Started { incarnation } => Some(incarnation),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Completion {
    Installed,
    Stale,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ReleaseResult {
    Stale,
    Retained { references: u32 },
    Removed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FileStatus {
    Missing,
    Pending,
    Ready,
}

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FilePhase {
    Pending {
        source: PendingSource,
    },

    Loaded {
        span: SourceSpan,
        from_packing: bool,
        #[serde_as(as = "crate::snapshot::SharedBytes")]
        file: Arc<[u8]>,
        digest: [u8; 32],
    },
    Ready {
        span: SourceSpan,
        from_packing: bool,
        /// Exact loaded Kods allocation. A source row can be replaced while
        /// this Arc and its member Arcs remain resident.
        #[serde_as(as = "crate::snapshot::SharedBytes")]
        file: Arc<[u8]>,
        #[serde_as(as = "Vec<Option<crate::snapshot::SharedBytes>>")]
        members: Vec<Option<Arc<[u8]>>>,
        digest: [u8; 32],
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FileNode {
    pub incarnation: u64,
    /// Low 31 bits count ordinary users; bit 31 is the priority flag.
    pub references: u32,
    pub phase: FilePhase,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CharacterFiles {
    nodes: BTreeMap<CharacterFileKey, FileNode>,
    next_incarnation: u64,
}

impl Default for CharacterFiles {
    fn default() -> Self {
        Self {
            nodes: BTreeMap::new(),
            next_incarnation: 1,
        }
    }
}

impl CharacterFiles {
    pub fn contains(&self, key: CharacterFileKey) -> bool {
        self.nodes.contains_key(&key)
    }

    pub fn node(&self, key: CharacterFileKey) -> Option<&FileNode> {
        self.nodes.get(&key)
    }

    pub fn nodes(&self) -> &BTreeMap<CharacterFileKey, FileNode> {
        &self.nodes
    }

    pub fn incarnation(&self, key: CharacterFileKey) -> Option<u64> {
        self.nodes.get(&key).map(|node| node.incarnation)
    }

    pub fn status(&self, key: CharacterFileKey, incarnation: u64) -> FileStatus {
        let Some(node) = self
            .nodes
            .get(&key)
            .filter(|node| node.incarnation == incarnation)
        else {
            return FileStatus::Missing;
        };
        match node.phase {
            FilePhase::Pending { .. } => FileStatus::Pending,
            FilePhase::Loaded { .. } | FilePhase::Ready { .. } => FileStatus::Ready,
        }
    }

    pub fn is_loading(&self, kind: u8) -> bool {
        self.nodes
            .iter()
            .any(|(key, node)| key.kind == kind && matches!(node.phase, FilePhase::Pending { .. }))
    }

    pub fn is_pristine(&self) -> bool {
        self.next_incarnation == 1 && self.nodes.is_empty()
    }

    /// Checks for a shared node before consulting source metadata.
    /// The supplied packed bytes must already be the first ready row's exact
    /// member copy. A source miss cannot create a new node.
    pub fn load(
        &mut self,
        key: CharacterFileKey,
        span: Option<SourceSpan>,
        packed: Option<Arc<[u8]>>,
    ) -> LoadResult {
        self.load_count(key, span, packed, 1)
    }

    /// The raw count: low values add references; bit 31 marks a
    /// priority/script owner.
    pub fn load_count(
        &mut self,
        key: CharacterFileKey,
        span: Option<SourceSpan>,
        packed: Option<Arc<[u8]>>,
        count: u32,
    ) -> LoadResult {
        if key.kind != ACTION_KIND && key.kind != ALGORITHM_KIND {
            return LoadResult::Refused(LoadRefusal::InvalidKind);
        }
        if let Some(node) = self.nodes.get_mut(&key) {
            node.references = if count & 0x8000_0000 != 0 {
                node.references | 0x8000_0000
            } else {
                node.references.wrapping_add(count)
            };
            return LoadResult::Joined {
                incarnation: node.incarnation,
                ready: matches!(
                    node.phase,
                    FilePhase::Loaded { .. } | FilePhase::Ready { .. }
                ),
                references: node.references,
            };
        }
        let Some(span) = span.filter(|span| span.length != 0) else {
            return LoadResult::Refused(LoadRefusal::MissingSource);
        };
        let incarnation = self.next_incarnation;
        self.next_incarnation = self.next_incarnation.wrapping_add(1).max(1);
        let source = match packed {
            Some(bytes) => {
                let mut hash = Digest::new();
                hash.update(&bytes);
                PendingSource::Packed {
                    span,
                    bytes,
                    digest: hash.finish(),
                }
            }
            None => PendingSource::Direct { span },
        };
        self.nodes.insert(
            key,
            FileNode {
                incarnation,
                references: count,
                phase: FilePhase::Pending { source },
            },
        );
        LoadResult::Started { incarnation }
    }

    pub fn pending(&self) -> impl Iterator<Item = PendingFile> + '_ {
        self.nodes.iter().filter_map(|(&key, node)| {
            let FilePhase::Pending { source } = &node.phase else {
                return None;
            };
            Some(PendingFile {
                key,
                incarnation: node.incarnation,
                source: source.clone(),
            })
        })
    }

    pub fn pending_file(&self, key: CharacterFileKey, incarnation: u64) -> Option<PendingFile> {
        let node = self.nodes.get(&key)?;
        if node.incarnation != incarnation {
            return None;
        }
        let FilePhase::Pending { source } = &node.phase else {
            return None;
        };
        Some(PendingFile {
            key,
            incarnation,
            source: source.clone(),
        })
    }

    pub fn complete_loaded(
        &mut self,
        key: CharacterFileKey,
        incarnation: u64,
        bytes: Arc<[u8]>,
    ) -> io::Result<Completion> {
        let Some(node) = self.nodes.get(&key) else {
            return Ok(Completion::Stale);
        };
        if node.incarnation != incarnation {
            return Ok(Completion::Stale);
        }
        let FilePhase::Pending { source } = &node.phase else {
            return Ok(Completion::Stale);
        };
        let span = source.span();
        let from_packing = matches!(source, PendingSource::Packed { .. });

        let file = match source {
            PendingSource::Packed {
                bytes: selected, ..
            } => Arc::clone(selected),
            PendingSource::Direct { .. } => {
                // The host read exactly this span of the disc.
                disc::note(
                    &bytes,
                    disc::DiscKey::Range {
                        disk: span.disk,
                        offset: span.offset,
                        length: span.length,
                    },
                );
                bytes
            }
        };
        if !from_packing && file.len() as u64 != span.length {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "character file read length differs from source span",
            ));
        }
        let mut hasher = Digest::new();
        hasher.update(&file);
        let digest = hasher.finish();
        let node = self.nodes.get_mut(&key).expect("validated live node");
        node.phase = FilePhase::Loaded {
            span,
            from_packing,
            file,
            digest,
        };
        Ok(Completion::Installed)
    }

    pub fn develop(&mut self, key: CharacterFileKey, incarnation: u64) -> io::Result<Completion> {
        let Some(node) = self.nodes.get(&key) else {
            return Ok(Completion::Stale);
        };
        if node.incarnation != incarnation {
            return Ok(Completion::Stale);
        }
        let FilePhase::Loaded {
            span,
            from_packing,
            file,
            ..
        } = &node.phase
        else {
            return Ok(Completion::Stale);
        };
        let (span, from_packing, file) = (*span, *from_packing, Arc::clone(file));
        let file: Arc<[u8]> = if file.get(..3) == Some(b"SLZ") {
            match decode_first_slz(&file) {
                Ok(decoded) => {
                    let decoded: Arc<[u8]> = Arc::from(decoded);
                    if let Some(parent) = disc::key_of(&file) {
                        disc::note(
                            &decoded,
                            disc::DiscKey::Slz {
                                parent: Box::new(parent),
                            },
                        );
                    }
                    decoded
                }
                Err(error) => {
                    self.nodes.remove(&key);
                    return Err(error);
                }
            }
        } else {
            file
        };
        let members = split_members(&file, disc::key_of(&file));
        let mut hasher = Digest::new();
        hasher.update(&file);
        let digest = hasher.finish();
        let node = self.nodes.get_mut(&key).expect("validated live node");
        node.phase = FilePhase::Ready {
            span,
            from_packing,
            file,
            members,
            digest,
        };
        Ok(Completion::Installed)
    }

    pub fn complete(
        &mut self,
        key: CharacterFileKey,
        incarnation: u64,
        bytes: Arc<[u8]>,
    ) -> io::Result<Completion> {
        match self.complete_loaded(key, incarnation, bytes)? {
            Completion::Installed => self.develop(key, incarnation),
            Completion::Stale => Ok(Completion::Stale),
        }
    }

    /// A source/read or decode failure removes the matching node. Actors may
    /// retain their numeric selector until a later detach/replacement.
    pub fn fail(&mut self, key: CharacterFileKey, incarnation: u64) -> Completion {
        if self
            .nodes
            .get(&key)
            .is_some_and(|node| node.incarnation == incarnation)
        {
            self.nodes.remove(&key);
            Completion::Installed
        } else {
            Completion::Stale
        }
    }

    pub fn release(&mut self, key: CharacterFileKey, incarnation: u64) -> ReleaseResult {
        self.release_amount(key, incarnation, 1)
    }

    /// The release amount: -1 removes every reference; another
    /// high-bit amount clears the priority bit; a low amount subtracts.
    pub fn release_amount(
        &mut self,
        key: CharacterFileKey,
        incarnation: u64,
        amount: u32,
    ) -> ReleaseResult {
        let Some(node) = self.nodes.get_mut(&key) else {
            return ReleaseResult::Stale;
        };
        if node.incarnation != incarnation {
            return ReleaseResult::Stale;
        }
        node.references = if amount == u32::MAX {
            0
        } else if amount & 0x8000_0000 != 0 {
            node.references & 0x7fff_ffff
        } else {
            let ordinary = node.references & 0x7fff_ffff;
            (node.references & 0x8000_0000) | ordinary.saturating_sub(amount)
        };
        if node.references != 0 {
            return ReleaseResult::Retained {
                references: node.references,
            };
        }
        self.nodes.remove(&key);
        ReleaseResult::Removed
    }

    /// Action selector zero scans the append-ordered list. Algorithm lists always match exactly.
    /// Removing a row advances to its successor before the loop increment,
    /// so the immediate successor is skipped.
    pub fn release_selection(&mut self, selection: CharacterFileKey, mut amount: u32) {
        if selection.kind == ALGORITHM_KIND {
            if let Some(serial) = self.incarnation(selection) {
                self.release_amount(selection, serial, amount);
            }
            return;
        }
        let mut order: Vec<_> = self
            .nodes
            .iter()
            .filter(|(key, _)| key.kind == selection.kind)
            .map(|(&key, node)| (node.incarnation, key))
            .collect();
        order.sort_unstable_by_key(|entry| entry.0);
        let mut index = 0;
        while let Some(&(incarnation, key)) = order.get(index) {
            if key.character != selection.character
                || (selection.list != 0 && key.list != selection.list)
            {
                index += 1;
                continue;
            }
            if amount < 0x8000_0000 {
                if let Some(node) = self.nodes.get(&key) {
                    amount = amount.min(node.references & 0x7fff_ffff);
                }
            }
            let removed = self.release_amount(key, incarnation, amount) == ReleaseResult::Removed;
            if selection.list != 0 {
                break;
            }
            index += if removed { 2 } else { 1 };
        }
    }

    pub fn ready_file(&self, key: CharacterFileKey, incarnation: u64) -> Option<Arc<[u8]>> {
        let node = self.nodes.get(&key)?;
        if node.incarnation != incarnation {
            return None;
        }
        let FilePhase::Ready { file, .. } = &node.phase else {
            return None;
        };
        Some(Arc::clone(file))
    }

    pub fn ready_member(
        &self,
        key: CharacterFileKey,
        incarnation: u64,
        member: usize,
    ) -> Option<Arc<[u8]>> {
        let node = self.nodes.get(&key)?;
        if node.incarnation != incarnation {
            return None;
        }
        let FilePhase::Ready { members, .. } = &node.phase else {
            return None;
        };
        members.get(member)?.clone()
    }

    pub fn action_message_member(
        &self,
        key: CharacterFileKey,
        incarnation: u64,
    ) -> Option<Arc<[u8]>> {
        if key.kind != ACTION_KIND {
            return None;
        }
        self.ready_member(key, incarnation, 1)
    }

    pub fn retained_bytes(&self) -> usize {
        self.nodes
            .values()
            .map(|node| match &node.phase {
                FilePhase::Pending {
                    source: PendingSource::Packed { bytes, .. },
                } => bytes.len(),
                FilePhase::Pending {
                    source: PendingSource::Direct { .. },
                } => 0,
                FilePhase::Loaded { file, .. } => file.len(),
                FilePhase::Ready { file, members, .. } => {
                    let mut seen = HashSet::new();
                    file.len()
                        + members
                            .iter()
                            .flatten()
                            .filter(|member| seen.insert(member.as_ptr()))
                            .map(|member| member.len())
                            .sum::<usize>()
                }
            })
            .sum()
    }

    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        word(self.next_incarnation as u32);
        word((self.next_incarnation >> 32) as u32);
        word(self.nodes.len() as u32);
        for (key, node) in &self.nodes {
            word(u32::from(key.character));
            word(u32::from(key.kind));
            word(u32::from(key.list));
            word(node.incarnation as u32);
            word((node.incarnation >> 32) as u32);
            word(node.references);
            let (phase, span, digest) = match &node.phase {
                FilePhase::Pending {
                    source: PendingSource::Direct { span },
                } => (1, *span, None),
                FilePhase::Pending {
                    source: PendingSource::Packed { span, digest, .. },
                } => (2, *span, Some(*digest)),
                FilePhase::Loaded {
                    span,
                    from_packing,
                    digest,
                    ..
                } => (if *from_packing { 6 } else { 5 }, *span, Some(*digest)),
                FilePhase::Ready {
                    span,
                    from_packing,
                    digest,
                    ..
                } => (if *from_packing { 4 } else { 3 }, *span, Some(*digest)),
            };
            word(phase);
            word(span.disk);
            for value in [span.offset, span.length] {
                word(value as u32);
                word((value >> 32) as u32);
            }
            if let Some(digest) = digest {
                for chunk in digest.chunks_exact(4) {
                    word(u32::from_le_bytes(chunk.try_into().unwrap_or_default()));
                }
            }
        }
    }
}

/// A developed character file: its first SLZ chain, decoded. Disc readers
/// rebuild a developed file from its packed bytes with this same function.
pub fn decode_first_slz(bytes: &[u8]) -> io::Result<Vec<u8>> {
    let header = slz::Header::parse(bytes)?;
    let encoded_len = usize::try_from(header.compressed_size)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "SLZ encoded size overflow"))?;
    let raw_len = usize::try_from(header.raw_size)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "SLZ raw size overflow"))?;
    let end = 16usize
        .checked_add(encoded_len)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "SLZ extent overflow"))?;
    let payload = bytes
        .get(16..end)
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "truncated character SLZ"))?;
    slz::decode_payload(payload, header.mode, raw_len, 128 * 1024 * 1024)
}

fn split_members(bytes: &[u8], parent: Option<disc::DiscKey>) -> Vec<Option<Arc<[u8]>>> {
    // A file object's readiness does not depend on every optional Kods
    // member being valid. Missing or malformed members remain unavailable
    // while the file allocation itself stays resident.
    let Ok(kods) = Kods::parse(bytes, 0) else {
        return Vec::new();
    };
    let mut members = vec![None; kods.count];
    let mut runs: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for slot in 0..kods.count {
        if let Ok(Some(offset)) = kods.internal_address(slot) {
            runs.entry(offset).or_default().push(slot);
        }
    }
    let offsets: Vec<_> = runs.keys().copied().collect();
    for (index, offset) in offsets.iter().copied().enumerate() {
        let end = offsets.get(index + 1).copied().unwrap_or(bytes.len());
        let Some(payload) = bytes.get(offset..end) else {
            continue;
        };
        let allocation: Arc<[u8]> = Arc::from(payload);
        if let Some(parent) = &parent {
            disc::note(
                &allocation,
                disc::DiscKey::Slice {
                    parent: Box::new(parent.clone()),
                    start: offset as u64,
                    length: payload.len() as u64,
                },
            );
        }
        if let Some(slots) = runs.get(&offset) {
            for &slot in slots {
                members[slot] = Some(Arc::clone(&allocation));
            }
        }
    }
    members
}

#[cfg(test)]
#[path = "../tests/unit/character_files/tests.rs"]
mod tests;
