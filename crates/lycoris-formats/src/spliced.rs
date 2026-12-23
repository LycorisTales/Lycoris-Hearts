//! A disc file as parts: ranges of the base file and owned bytes.
//!
//! The mod layer never holds a whole rebuilt file. A replaced member changes a
//! few ranges of a file (the member itself, offset tables), and every other
//! byte is the base file's, at a moved offset. [`SplicedFile`] records that,
//! composes further edits on top ([`SplicedFile::splice`]) and serves reads by
//! fetching only the base ranges a read touches ([`SplicedFile::read`]).
//!
//! A whole file a mod supplies (music, a movie) is not held either: a
//! [`Part::Stream`] reads the ranges asked for from the mod's own file through
//! a [`PieceRead`].
use crate::{kods::Splice, source::AssetSource};
use lycoris_core::DiskIndex;
use std::{fmt, io, sync::Arc};

/// Bytes a spliced file reads on demand from outside the base disc (a file
/// in a mod).
pub trait PieceRead: Send + Sync + fmt::Debug {
    /// The piece's length in bytes.
    fn len(&self) -> u64;
    /// Whether the piece is empty.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// `len` bytes from `offset` (inside the piece).
    fn read(&self, offset: u64, len: u64) -> io::Result<Vec<u8>>;
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// One run of a spliced file's content.
#[derive(Debug, Clone)]
pub enum Part {
    /// `len` bytes of the base file starting at `offset`.
    Base { offset: u64, len: u64 },
    /// `len` bytes of `data` starting at `start`.
    Bytes {
        data: Arc<[u8]>,
        start: usize,
        len: usize,
    },
    /// `len` bytes of `piece` starting at `offset`, read when asked for.
    Stream {
        piece: Arc<dyn PieceRead>,
        offset: u64,
        len: u64,
    },
}

impl PartialEq for Part {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Base { offset, len },
                Self::Base {
                    offset: other_offset,
                    len: other_len,
                },
            ) => offset == other_offset && len == other_len,
            (
                Self::Bytes { data, start, len },
                Self::Bytes {
                    data: other_data,
                    start: other_start,
                    len: other_len,
                },
            ) => data == other_data && start == other_start && len == other_len,
            (
                Self::Stream { piece, offset, len },
                Self::Stream {
                    piece: other_piece,
                    offset: other_offset,
                    len: other_len,
                },
            ) => Arc::ptr_eq(piece, other_piece) && offset == other_offset && len == other_len,
            _ => false,
        }
    }
}

impl Eq for Part {}

impl Part {
    pub fn len(&self) -> u64 {
        match self {
            Self::Base { len, .. } | Self::Stream { len, .. } => *len,
            Self::Bytes { len, .. } => *len as u64,
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// The part's bytes `from..from + len` (relative to the part).
    fn sub(&self, from: u64, len: u64) -> Self {
        match self {
            Self::Base { offset, .. } => Self::Base {
                offset: offset + from,
                len,
            },
            Self::Bytes { data, start, .. } => Self::Bytes {
                data: Arc::clone(data),
                start: start + from as usize,
                len: len as usize,
            },
            Self::Stream { piece, offset, .. } => Self::Stream {
                piece: Arc::clone(piece),
                offset: offset + from,
                len,
            },
        }
    }
}

/// A disc file made of base ranges and owned bytes, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplicedFile {
    parts: Vec<Part>,
    len: u64,
}

impl SplicedFile {
    /// The base file of `base_len` bytes, unchanged.
    pub fn identity(base_len: u64) -> Self {
        let parts = if base_len == 0 {
            Vec::new()
        } else {
            vec![Part::Base {
                offset: 0,
                len: base_len,
            }]
        };
        Self {
            parts,
            len: base_len,
        }
    }

    /// A whole file read from `piece` on demand.
    pub fn streamed(piece: Arc<dyn PieceRead>) -> Self {
        let len = piece.len();
        let parts = if len == 0 {
            Vec::new()
        } else {
            vec![Part::Stream {
                piece,
                offset: 0,
                len,
            }]
        };
        Self { parts, len }
    }

    /// A whole file held in memory (one a mod adds).
    pub fn owned(data: Arc<[u8]>) -> Self {
        let len = data.len();
        let parts = if len == 0 {
            Vec::new()
        } else {
            vec![Part::Bytes {
                data,
                start: 0,
                len,
            }]
        };
        Self {
            parts,
            len: len as u64,
        }
    }

    pub fn len(&self) -> u64 {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn parts(&self) -> &[Part] {
        &self.parts
    }
    /// Bytes this file holds itself (not read from the base file).
    pub fn owned_bytes(&self) -> u64 {
        self.parts
            .iter()
            .filter(|part| matches!(part, Part::Bytes { .. }))
            .map(Part::len)
            .sum()
    }

    /// The parts covering content `start..end`.
    fn slice(&self, start: u64, end: u64, out: &mut Vec<Part>) {
        let mut at = 0u64;
        for part in &self.parts {
            let part_end = at + part.len();
            let from = start.max(at);
            let to = end.min(part_end);
            if from < to {
                out.push(part.sub(from - at, to - from));
            }
            at = part_end;
            if at >= end {
                break;
            }
        }
    }

    /// This file with `splices` applied, each replaced by the matching entry
    /// of `contents`. Splices are relative to this file's current content,
    /// sorted by start and not overlapping, as the writers produce them.
    pub fn splice(&self, splices: &[Splice], contents: Vec<Arc<[u8]>>) -> io::Result<Self> {
        if splices.len() != contents.len() {
            return Err(invalid("splice and content counts differ"));
        }
        let mut parts = Vec::new();
        let mut at = 0u64;
        let mut len = 0u64;
        for (splice, content) in splices.iter().zip(contents) {
            if splice.start < at
                || splice.end < splice.start
                || splice.end > self.len
                || content.len() as u64 != splice.len
            {
                return Err(invalid("splices are unsorted, overlapping or out of range"));
            }
            self.slice(at, splice.start, &mut parts);
            len += splice.start - at;
            if !content.is_empty() {
                let content_len = content.len();
                parts.push(Part::Bytes {
                    data: content,
                    start: 0,
                    len: content_len,
                });
            }
            len += splice.len;
            at = splice.end;
        }
        self.slice(at, self.len, &mut parts);
        len += self.len - at;
        // Join neighbouring base ranges that continue each other.
        let mut joined: Vec<Part> = Vec::with_capacity(parts.len());
        for part in parts {
            if let (
                Some(Part::Base {
                    offset: last_offset,
                    len: last_len,
                }),
                Part::Base { offset, len },
            ) = (joined.last_mut(), &part)
                && *last_offset + *last_len == *offset
            {
                *last_len += len;
                continue;
            }
            joined.push(part);
        }
        Ok(Self { parts: joined, len })
    }

    /// `length` bytes from `offset`, fetching base ranges from `base`'s
    /// `disk` as needed.
    pub fn read(
        &self,
        base: &dyn AssetSource,
        disk: DiskIndex,
        offset: u64,
        length: u64,
    ) -> io::Result<Vec<u8>> {
        let end = offset
            .checked_add(length)
            .filter(|&end| end <= self.len)
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::UnexpectedEof, "read range exceeds source")
            })?;
        let capacity = usize::try_from(length).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "read length exceeds address space",
            )
        })?;
        let mut out = Vec::new();
        out.try_reserve_exact(capacity).map_err(io::Error::other)?;
        let mut pieces = Vec::new();
        self.slice(offset, end, &mut pieces);
        for piece in pieces {
            match piece {
                Part::Base { offset, len } => out.extend(base.read_range(disk, offset, len)?),
                Part::Bytes { data, start, len } => {
                    out.extend_from_slice(&data[start..start + len]);
                }
                Part::Stream { piece, offset, len } => {
                    let bytes = piece.read(offset, len)?;
                    if bytes.len() as u64 != len {
                        return Err(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "a mod file returned fewer bytes than asked for",
                        ));
                    }
                    out.extend(bytes);
                }
            }
        }
        Ok(out)
    }
}
