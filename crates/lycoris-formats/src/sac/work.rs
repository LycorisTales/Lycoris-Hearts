//! Bounded, portable SAC producer, reconstruction, return and small-ring work.
//!
//! Immutable input is prepared outside simulation. Every operation clones a
//! numeric checkpoint and commits after validation. No device, pointer identity,
//! timer, or independently advancing decoder participates in this state.
use super::{
    EncodedStream, EntropyHistory, ExpandedChannels, StreamCursor,
    arithmetic::{Portable, PortableCheckpoint},
    decoder::{self, FrameParameters},
    pcm_window::{self, OutputMarker},
    recovery::Recovery,
};
use lycoris_core::sha256::Sha256;
use std::{
    cell::RefCell,
    collections::VecDeque,
    io,
    sync::{Arc, OnceLock, Weak},
};

pub const VERSION: u32 = 1;
pub const SOURCE_LIMIT: usize = 128 * 1024 * 1024;
pub const FRAME_INDEX_LIMIT: usize = 65_536;
pub const CELL_CAPACITY: usize = 3;
pub const RING_BYTES: usize = 0x18000;
pub const HALF_BYTES: usize = RING_BYTES / 2;
pub const BLOCK_FRAMES: usize = 1024;
pub const BLOCK_BYTES: usize = 0x1000;
pub const CHECKPOINT_LIMIT: usize = 192 * 1024;
/// Private identity storage included inline by enclosing checkpoint owners.
pub const CHECKPOINT_DIGEST_CACHE_HEADER_BYTES: usize = std::mem::size_of::<RingDigest>();
pub const PRODUCER_LIMIT: usize = 16 * 1024;
pub const TABLE_LENGTHS: [usize; 3] = [4400, 4144, 2208];
pub const TABLE_HASHES: [&str; 3] = [
    "921984646e3696dff1266295d486f66f374b1169cdc2bb9b4999d5c99355d01d",
    "8fef4fc68763381e638183d7dfa815669f91816c166ae76569561b4f486d2f4a",
    "3d48c858430d3a98da799f66c136cd3f83140229d82f5ae11d4e9aeb75e350f9",
];

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}
fn unsupported(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message.into())
}
pub fn hash(bytes: &[u8]) -> [u8; 32] {
    let mut sha = Sha256::new();
    sha.update(bytes);
    sha.finish()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceIdentity {
    pub version: u32,
    pub bytes: u32,
    pub sha256: [u8; 32],
    pub table_hashes: [[u8; 32]; 3],
    pub profile_hash: [u8; 32],
    pub model_offset: u32,
    pub model_bytes: u32,
    pub first_frame: u32,
    pub frame_count: u32,
    pub final_sequence: u16,
    pub final_samples: u16,
    pub loop_sequence: u16,
    pub loop_samples: u16,
    pub loop_cursor: Option<StreamCursor>,
    pub joint_stereo: bool,
}

impl SourceIdentity {
    pub fn fold_digest(&self, sha: &mut Sha256) {
        sha.update(b"sac-source-work-identity-v1\0");
        for value in [
            self.version,
            self.bytes,
            self.model_offset,
            self.model_bytes,
            self.first_frame,
            self.frame_count,
        ] {
            sha.update(&value.to_le_bytes());
        }
        sha.update(&self.sha256);
        for value in self.table_hashes {
            sha.update(&value);
        }
        sha.update(&self.profile_hash);
        for value in [
            self.final_sequence,
            self.final_samples,
            self.loop_sequence,
            self.loop_samples,
        ] {
            sha.update(&value.to_le_bytes());
        }
        sha.update(&[self.joint_stereo as u8, self.loop_cursor.is_some() as u8]);
        if let Some(cursor) = self.loop_cursor {
            fold_cursor(cursor, sha);
        }
    }
}

/// Parsed, identity-checked VU tables. This is shared by legacy and staged
/// reconstruction; the payloads are built in ([`super::builtin`]).
#[derive(Clone)]
pub struct QualifiedTables {
    pub tables: Arc<decoder::Tables>,
    pub hashes: [[u8; 32]; 3],
}
impl std::fmt::Debug for QualifiedTables {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QualifiedTables")
            .field("hashes", &self.hashes)
            .finish()
    }
}
impl QualifiedTables {
    /// The built-in tables, qualified once per process and then shared.
    pub fn builtin() -> io::Result<Self> {
        static BUILTIN: OnceLock<QualifiedTables> = OnceLock::new();
        if let Some(tables) = BUILTIN.get() {
            return Ok(tables.clone());
        }
        let tables = Self::from_payloads([
            &super::builtin::PASS1,
            &super::builtin::IDCT,
            &super::builtin::PASS3,
        ])?;
        Ok(BUILTIN.get_or_init(|| tables).clone())
    }

    pub fn from_payloads(payloads: [&[u8]; 3]) -> io::Result<Self> {
        for (index, bytes) in payloads.into_iter().enumerate() {
            if bytes.len() != TABLE_LENGTHS[index]
                || Sha256::digest_hex(bytes) != TABLE_HASHES[index]
            {
                return Err(invalid(format!("SAC work table {index} identity mismatch")));
            }
        }
        Ok(Self {
            tables: Arc::new(decoder::Tables {
                pass1: super::pass1::Tables::from_static_reference(payloads[0])?,
                idct: super::idct::Tables::from_static_reference(payloads[1])?,
                pass3: super::pass3::Tables::from_static_reference(payloads[2])?,
            }),
            hashes: payloads.map(hash),
        })
    }
}

#[derive(Clone, Debug)]
struct FrameIndex {
    before: StreamCursor,
    frame: u32,
    after: StreamCursor,
    sequence: u16,
}

/// Cache warmth is irrelevant: this owner is immutable and each restored
/// checkpoint is rebound by complete source, table and profile identity.
pub struct PreparedSource {
    pub identity: SourceIdentity,
    input: Arc<[u8]>,
    tables: Arc<decoder::Tables>,
    model: super::ProbabilityModel,
    index: Vec<FrameIndex>,
}
impl std::fmt::Debug for PreparedSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedSource")
            .field("identity", &self.identity)
            .finish()
    }
}
impl PreparedSource {
    pub fn prepare(input: Arc<[u8]>, tables: &QualifiedTables) -> io::Result<Self> {
        if input.len() > SOURCE_LIMIT {
            return Err(invalid("SAC source exceeds 128 MiB"));
        }
        let mut stream = EncodedStream::parse(&input)?;
        let first = stream.cursor()?;
        let model_offset = u32::from_le_bytes([input[0], input[1], input[2], input[3]]);
        let model = stream.model().clone();
        let loop_entry = stream.loop_entry()?;
        let final_samples = stream.final_frame_samples()? as u16;
        let final_sequence = stream.final_sequence();
        let joint_stereo = stream.joint_stereo();
        let mut index = Vec::new();
        while !stream.cursor()?.finished {
            if index.len() == FRAME_INDEX_LIMIT {
                return Err(invalid("SAC frame index exceeds 65536"));
            }
            let before = stream.cursor()?;
            let (frame, _) = stream.frame_input()?;
            let decoded = stream
                .next_frame()?
                .ok_or_else(|| invalid("SAC index ended before final frame"))?;
            if index
                .last()
                .is_some_and(|row: &FrameIndex| row.sequence >= decoded.sequence)
            {
                return Err(unsupported(
                    "SAC physical frame sequence is not strictly increasing",
                ));
            }
            index.push(FrameIndex {
                before,
                frame: frame as u32,
                after: stream.cursor()?,
                sequence: decoded.sequence,
            });
        }
        let loop_cursor = loop_entry
            .map(|entry| {
                index
                    .iter()
                    .find(|row| row.sequence == entry.sequence)
                    .map(|row| row.before)
                    .ok_or_else(|| {
                        invalid("SAC loop sequence is missing from verified frame index")
                    })
            })
            .transpose()?;
        let identity = SourceIdentity {
            version: VERSION, bytes: input.len() as u32, sha256: hash(&input),
            table_hashes: tables.hashes,
            profile_hash: hash(b"PortableSacVblank60Dma48kV1/small-ring/portable-arithmetic-v1/positive-zero-entry\0"),
            model_offset, model_bytes: first.offset - model_offset,
            first_frame: first.offset, frame_count: index.len() as u32,
            final_sequence, final_samples,
            loop_sequence: loop_entry.map_or(0, |entry| entry.sequence),
            loop_samples: loop_entry.map_or(0, |entry| entry.sample_offset as u16),
            loop_cursor, joint_stereo,
        };
        Ok(Self {
            identity,
            input,
            tables: tables.tables.clone(),
            model,
            index,
        })
    }
    pub fn input(&self) -> &[u8] {
        &self.input
    }
    pub fn tables(&self) -> &decoder::Tables {
        &self.tables
    }
    pub fn retained_bytes(&self) -> usize {
        self.input.len() + self.index.capacity() * std::mem::size_of::<FrameIndex>()
    }
    pub fn checkpoint(&self) -> Checkpoint {
        Checkpoint::new(self.identity.clone())
    }
    fn row(&self, cursor: StreamCursor) -> io::Result<&FrameIndex> {
        self.index
            .binary_search_by_key(&cursor.offset, |row| row.before.offset)
            .ok()
            .and_then(|index| self.index.get(index))
            .filter(|row| row.before == cursor)
            .ok_or_else(|| {
                invalid("SAC checkpoint cursor is not a qualified physical frame boundary")
            })
    }
    pub fn validate_checkpoint(&self, checkpoint: &Checkpoint) -> io::Result<()> {
        checkpoint.validate()?;
        if checkpoint.identity != self.identity {
            return Err(invalid("SAC checkpoint/source identity mismatch"));
        }
        if checkpoint.producer.cursor.finished {
            if !self
                .index
                .last()
                .is_some_and(|row| row.after == checkpoint.producer.cursor)
            {
                return Err(invalid(
                    "SAC finished cursor is not the verified final frame",
                ));
            }
        } else {
            self.row(checkpoint.producer.cursor)?;
        }
        for cell in &checkpoint.cells {
            if cell.frame.identity != self.identity {
                return Err(invalid("SAC prepared frame source mismatch"));
            }
            let row = self.row(cell.frame.before)?;
            if row.after != cell.frame.after || row.sequence != cell.frame.sequence {
                return Err(invalid("SAC prepared frame cursor/sequence mismatch"));
            }
        }
        Ok(())
    }
    /// Candidate execution is transactional, including Portable arithmetic.
    pub fn apply(&self, saved: &Checkpoint, request: WorkRequest) -> io::Result<WorkStep> {
        self.validate_checkpoint(saved)?;
        let mut next = saved.clone();
        let mut receipt = WorkReceipt {
            serial: next.next_receipt,
            kind: WorkReceiptKind::Blocked,
            sequence: None,
            physical_bytes: 0,
            entropy_bytes: 0,
            frames: 0,
            before: saved.digest(),
            after: [0; 32],
            pcm_hash: None,
        };
        next.next_receipt = next
            .next_receipt
            .checked_add(1)
            .ok_or_else(|| invalid("SAC receipt serial overflow"))?;
        let mut output = Vec::new();
        match request {
            WorkRequest::FillInput { bytes } => {
                let end = (next.producer.input_end as usize)
                    .saturating_add(bytes as usize)
                    .min(self.input.len());
                next.producer.input_end = end as u32;
                receipt.kind = WorkReceiptKind::InputFilled;
                receipt.physical_bytes = end as u32 - saved.producer.input_end;
            }
            WorkRequest::Prepare { parameters } => {
                self.prepare_frame(&mut next, parameters, &mut receipt)?
            }
            WorkRequest::BeginTransfer => {
                if next.transfer_pending {
                    return Err(unsupported(
                        "SAC portable policy admits one transfer packet",
                    ));
                }
                if next
                    .cells
                    .iter()
                    .any(|cell| cell.stage == CellStage::Prepared)
                {
                    for cell in &mut next.cells {
                        if cell.stage == CellStage::Prepared {
                            cell.stage = CellStage::Transferring;
                        }
                    }
                    next.transfer_pending = true;
                    receipt.kind = WorkReceiptKind::TransferSubmitted;
                }
            }
            WorkRequest::CompleteTransfer => {
                if !next.transfer_pending {
                    return Err(invalid("SAC transfer completion has no admitted packet"));
                }
                for cell in &mut next.cells {
                    if cell.stage == CellStage::Transferring {
                        cell.stage = CellStage::Transferred;
                    }
                }
                next.transfer_pending = false;
                receipt.kind = WorkReceiptKind::TransferCompleted;
            }
            WorkRequest::Reconstruct => self.reconstruct(&mut next, &mut receipt)?,
            WorkRequest::SubmitReturn => {
                if next.return_submitted {
                    return Err(invalid("SAC return already submitted"));
                }
                if next.pending_return.is_some() {
                    next.return_submitted = true;
                    receipt.kind = WorkReceiptKind::ReturnSubmitted;
                }
            }
            WorkRequest::AcceptReturn => next.accept_return(&mut receipt)?,
            WorkRequest::DmaRead { frames } => output = next.dma_read(frames, &mut receipt)?,
        }
        self.validate_checkpoint(&next)?;
        receipt.after = next.digest();
        Ok(WorkStep {
            next,
            receipt,
            output,
        })
    }
    fn prepare_frame(
        &self,
        next: &mut Checkpoint,
        parameters: FrameParameters,
        receipt: &mut WorkReceipt,
    ) -> io::Result<()> {
        if next.cells.len() >= CELL_CAPACITY {
            return Ok(());
        }
        if next.producer.cursor.finished {
            let Some(loop_cursor) = self.identity.loop_cursor else {
                // Csd 0x2D30/34 stops the producer and raises B1 after
                // preparing the final frame. It leaves that admitted cell
                // and any short reconstruction tail owned by the driver.
                // Management imports B1 separately; EOF is not decoder
                // failure, an immediate IsPlaying(false), or a padded block.
                return Ok(());
            };
            next.producer.cursor = loop_cursor;
            // Resident bytes do not bypass the actual bounded input admission.
            next.producer.input_end = loop_cursor.offset;
            next.producer.loop_cycle = next
                .producer
                .loop_cycle
                .checked_add(1)
                .ok_or_else(|| invalid("SAC loop cycle overflow"))?;
            next.producer.loop_next = true;
            return Ok(());
        }
        let row = self.row(next.producer.cursor)?;
        let available = next
            .producer
            .input_end
            .saturating_sub(next.producer.cursor.offset);
        if available < 0x520 && next.producer.input_end as usize != self.input.len() {
            return Ok(());
        }
        if available > 0x9bfff {
            return Err(unsupported(
                "SAC input availability exceeds native bounded ring",
            ));
        }
        if row.after.offset > next.producer.input_end {
            return Ok(());
        }
        let (frame, _) =
            super::Frame::parse(&self.input[row.frame as usize..row.after.offset as usize])?;
        let mut entropy = EntropyHistory::from_snapshot(next.producer.entropy);
        let expanded = entropy.decode(&self.model, frame)?;
        let marker = if frame.sequence == self.identity.final_sequence {
            OutputMarker::Final
        } else if next.producer.loop_next {
            OutputMarker::LoopEntry
        } else {
            OutputMarker::Ordinary
        };
        let origin = FrameOrigin {
            identity: self.identity.clone(),
            serial: next.next_frame,
            sequence: frame.sequence,
            loop_cycle: next.producer.loop_cycle,
            marker,
        };
        let prepared = PreparedFrame {
            identity: self.identity.clone(),
            origin,
            before: row.before,
            after: row.after,
            sequence: frame.sequence,
            expanded,
            parameters,
            physical_bytes: row.after.offset - row.before.offset,
        };
        receipt.kind = WorkReceiptKind::Prepared;
        receipt.sequence = Some(frame.sequence);
        receipt.physical_bytes = prepared.physical_bytes;
        receipt.entropy_bytes = prepared.expanded.entropy_bytes_consumed as u32;
        next.next_frame = next
            .next_frame
            .checked_add(1)
            .ok_or_else(|| invalid("SAC frame serial overflow"))?;
        next.producer.entropy = entropy.snapshot();
        next.producer.cursor = row.after;
        next.producer.eof = row.after.finished && self.identity.loop_cursor.is_none();
        next.producer.awaiting_independent = false;
        next.producer.loop_next = false;
        next.cells.push_back(FrameCell {
            frame: prepared,
            stage: CellStage::Prepared,
        });
        Ok(())
    }
    fn reconstruct(&self, next: &mut Checkpoint, receipt: &mut WorkReceipt) -> io::Result<()> {
        if next.pending_return.is_some() {
            return Ok(());
        }
        let Some(cell) = next
            .cells
            .front()
            .filter(|cell| cell.stage == CellStage::Transferred)
            .cloned()
        else {
            return Ok(());
        };
        let mut state = decoder::State {
            entropy: EntropyHistory::default(),
            synthesis: next.synthesis.clone(),
        };
        let mut arithmetic = Portable::from_snapshot(next.arithmetic)?;
        let decoded = state.reconstruct_expanded(
            cell.frame.sequence,
            &cell.frame.expanded,
            &self.tables,
            &cell.frame.parameters,
            &mut arithmetic,
        )?;
        let mut samples = [[0; 2]; BLOCK_FRAMES];
        let count = pcm_window::render(
            &decoded,
            cell.frame.origin.marker,
            self.identity.final_samples as usize,
            self.identity.loop_samples as usize,
            self.identity.joint_stereo,
            &mut samples,
        )?;
        next.synthesis = state.synthesis;
        next.arithmetic = arithmetic.snapshot();
        let start = next.partial.len();
        next.partial.extend_from_slice(&samples[..count]);
        next.partial_origins.push(PcmOrigin {
            origin: Some(cell.frame.origin.clone()),
            start: start as u16,
            frames: count as u16,
        });
        if next.partial.len() >= BLOCK_FRAMES {
            let remainder = next.partial.split_off(BLOCK_FRAMES);
            let pcm = std::mem::replace(&mut next.partial, remainder);
            let mut complete = Vec::new();
            let mut remainder = Vec::new();
            for origin in next.partial_origins.drain(..) {
                let begin = origin.start as usize;
                let end = begin + origin.frames as usize;
                if begin < BLOCK_FRAMES {
                    complete.push(PcmOrigin {
                        origin: origin.origin.clone(),
                        start: begin as u16,
                        frames: (end.min(BLOCK_FRAMES) - begin) as u16,
                    });
                }
                if end > BLOCK_FRAMES {
                    remainder.push(PcmOrigin {
                        origin: origin.origin,
                        start: begin.saturating_sub(BLOCK_FRAMES) as u16,
                        frames: (end - BLOCK_FRAMES) as u16,
                    });
                }
            }
            next.partial_origins = remainder;
            next.pending_return = Some(ReturnBlock {
                pcm: pcm.into(),
                origins: complete,
            });
        }
        next.cells.pop_front();
        receipt.kind = WorkReceiptKind::Reconstructed;
        receipt.sequence = Some(cell.frame.sequence);
        receipt.entropy_bytes = cell.frame.expanded.entropy_bytes_consumed as u32;
        receipt.frames = count as u32;
        receipt.pcm_hash = Some(pcm_hash(&samples[..count]));
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameOrigin {
    pub identity: SourceIdentity,
    pub serial: u64,
    pub sequence: u16,
    pub loop_cycle: u64,
    pub marker: OutputMarker,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PcmOrigin {
    pub origin: Option<FrameOrigin>,
    pub start: u16,
    pub frames: u16,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedFrame {
    pub identity: SourceIdentity,
    pub origin: FrameOrigin,
    pub before: StreamCursor,
    pub after: StreamCursor,
    pub sequence: u16,
    pub expanded: ExpandedChannels,
    pub parameters: FrameParameters,
    pub physical_bytes: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellStage {
    Prepared,
    Transferring,
    Transferred,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameCell {
    pub frame: PreparedFrame,
    pub stage: CellStage,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProducerState {
    pub cursor: StreamCursor,
    pub entropy: [[i16; 28]; 2],
    pub awaiting_independent: bool,
    pub loop_cycle: u64,
    pub loop_next: bool,
    pub input_end: u32,
    /// Native Csd B1; source management/retirement is a separate owner.
    pub eof: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProducerCheckpoint {
    pub identity: SourceIdentity,
    pub producer: ProducerState,
    pub cells: VecDeque<FrameCell>,
    pub next_frame: u64,
}
impl ProducerCheckpoint {
    pub fn retained_bytes(&self) -> usize {
        producer_bytes(self)
    }
    pub fn fold_digest(&self, sha: &mut Sha256) {
        sha.update(b"sac-work-producer-v1\0");
        self.identity.fold_digest(sha);
        fold_producer(&self.producer, sha);
        sha.update(&self.next_frame.to_le_bytes());
        sha.update(&(self.cells.len() as u32).to_le_bytes());
        for cell in &self.cells {
            fold_cell(cell, sha);
        }
    }
    pub fn validate(&self) -> io::Result<()> {
        if !self.cells.is_empty()
            || self.retained_bytes() > PRODUCER_LIMIT
            || self.producer.input_end > self.identity.bytes
            || self.producer.cursor.offset > self.identity.bytes
            || self.producer.eof
                != (self.producer.cursor.finished && self.identity.loop_cursor.is_none())
        {
            return Err(invalid(
                "SAC producer-only checkpoint has invalid cells/input bounds",
            ));
        }
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReturnBlock {
    pub pcm: Arc<[[i16; 2]]>,
    pub origins: Vec<PcmOrigin>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RingWrite {
    pub offset: u32,
    pub origins: Vec<PcmOrigin>,
}

// Own the exact immutable allocation, so pointer reuse or public copy-on-write
// cannot make a stale digest appear current. The proof itself is never folded.
#[derive(Clone)]
struct RingDigest {
    bytes: Arc<[u8]>,
    sha256: [u8; 32],
}
impl RingDigest {
    fn new(bytes: Arc<[u8]>) -> Self {
        let sha256 = hash(&bytes);
        Self { bytes, sha256 }
    }
    fn for_ring(&self, ring: &Arc<[u8]>) -> [u8; 32] {
        if Arc::ptr_eq(&self.bytes, ring) {
            self.sha256
        } else {
            // Imported/replaced public rings lack this checkpoint's proof.
            // The bounded worker cache still avoids hashing those bytes
            // repeatedly, with Weak ownership protecting copy-on-write.
            ring_digest(ring)
        }
    }
}
impl std::fmt::Debug for RingDigest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RingDigest")
            .field("bytes", &self.bytes.len())
            .field("sha256", &self.sha256)
            .finish()
    }
}

#[derive(Clone, Debug)]
pub struct Checkpoint {
    pub identity: SourceIdentity,
    pub producer: ProducerState,
    pub cells: VecDeque<FrameCell>,
    pub synthesis: super::pass3::History,
    pub arithmetic: PortableCheckpoint,
    pub partial: Vec<[i16; 2]>,
    pub partial_origins: Vec<PcmOrigin>,
    pub pending_return: Option<ReturnBlock>,
    pub transfer_pending: bool,
    pub return_submitted: bool,
    /// Native planar blocks, including initially zeroed unread halves.
    pub ring: Arc<[u8]>,
    ring_digest: RingDigest,
    pub ring_origins: Vec<RingWrite>,
    pub ring_write: u32,
    pub ring_read: u32,
    pub half_ready: [bool; 2],
    pub first_on: bool,
    pub full_returns: u64,
    pub source_frames_read: u64,
    pub next_frame: u64,
    pub next_receipt: u64,
}
impl Checkpoint {
    pub fn new(identity: SourceIdentity) -> Self {
        let ring: Arc<[u8]> = vec![0; RING_BYTES].into();
        let ring_digest = RingDigest::new(Arc::clone(&ring));
        Self {
            producer: ProducerState {
                cursor: StreamCursor {
                    offset: identity.first_frame,
                    finished: false,
                },
                entropy: [[0; 28]; 2],
                awaiting_independent: false,
                loop_cycle: 0,
                loop_next: false,
                input_end: identity.first_frame,
                eof: false,
            },
            identity,
            cells: VecDeque::new(),
            synthesis: super::pass3::History::default(),
            arithmetic: PortableCheckpoint::default(),
            partial: Vec::new(),
            partial_origins: Vec::new(),
            pending_return: None,
            transfer_pending: false,
            return_submitted: false,
            ring,
            ring_digest,
            ring_origins: Vec::new(),
            ring_write: 0,
            // Fresh midpoint first-on loads BASE at Csd 0x2148, then +0x800
            // at 0x2198. The alternate first-on-at-wrap uses midpoint.
            ring_read: 0x800,
            half_ready: [false; 2],
            first_on: false,
            full_returns: 0,
            source_frames_read: 0,
            next_frame: 1,
            next_receipt: 1,
        }
    }
    pub fn producer_checkpoint(&self) -> io::Result<ProducerCheckpoint> {
        // Csd export16 (5298..53B0) copies producer header/history/input
        // under its critical section while transport/reconstruction continues.
        // Its gate is the active producer phase, not an idle transfer/return.
        // Those packets remain owned by this live checkpoint; Pop restores
        // the producer future while discarding transport/PCM staging below.
        let saved = ProducerCheckpoint {
            identity: self.identity.clone(),
            producer: self.producer.clone(),
            cells: VecDeque::new(),
            next_frame: self.next_frame,
        };
        if producer_bytes(&saved) > PRODUCER_LIMIT {
            return Err(invalid("SAC retained producer exceeds 16 KiB"));
        }
        Ok(saved)
    }
    /// Start another producer on the existing native CSac/IOP ring owner.
    /// USA manager 0x12F3A8 and Pop 0x12F508 use the same CSound+0x90
    /// object. Play 0x13B3D0 reinitializes queues, not synthesis history.
    pub fn restart_producer(&mut self, identity: &SourceIdentity) -> io::Result<()> {
        self.restore_producer(&ProducerCheckpoint {
            identity: identity.clone(),
            producer: ProducerState {
                cursor: StreamCursor {
                    offset: identity.first_frame,
                    finished: false,
                },
                entropy: [[0; 28]; 2],
                awaiting_independent: false,
                loop_cycle: 0,
                loop_next: false,
                input_end: identity.first_frame,
                eof: false,
            },
            cells: VecDeque::new(),
            next_frame: 1,
        })
    }
    /// Restore the IOP producer while the sole EE synthesis/ring owner lives.
    /// Csd 0x37C0..0x385C matches the requested source to the saved Push;
    /// an intervening source does not change that admission. Table/arithmetic
    /// qualification must still agree, and the caller must bind the resulting
    /// checkpoint to the matching PreparedSource before executing lower work.
    pub fn restore_producer(&mut self, saved: &ProducerCheckpoint) -> io::Result<()> {
        self.validate()?;
        saved.validate()?;
        if saved.identity.version != self.identity.version
            || saved.identity.table_hashes != self.identity.table_hashes
            || saved.identity.profile_hash != self.identity.profile_hash
        {
            return Err(unsupported(
                "SAC source rebind requires the same qualified synthesis profile",
            ));
        }
        let mut next = self.clone();
        next.identity = saved.identity.clone();
        next.producer = saved.producer.clone();
        next.cells.clear();
        next.next_frame = saved.next_frame;
        next.partial.clear();
        next.partial_origins.clear();
        next.pending_return = None;
        next.transfer_pending = false;
        next.return_submitted = false;
        next.half_ready = [false; 2];
        next.first_on = false;
        next.ring_write = 0;
        next.ring_read = 0x800;
        // Csd Play 0x4A9C/0x4AB8 calls 0x1644, which clears ring flags
        // and resets cursors without clearing PCM. Keep its bytes, provenance
        // and immutable digest proof until an actual return overwrites them.
        next.validate()?;
        *self = next;
        Ok(())
    }
    /// Auxiliary identity proof, including one old body after public ring
    /// replacement. Account it physically without shrinking the existing
    /// source/PCM checkpoint domain.
    pub fn digest_cache_retained_bytes(&self) -> usize {
        CHECKPOINT_DIGEST_CACHE_HEADER_BYTES + self.stale_ring_digest_bytes()
    }
    fn stale_ring_digest_bytes(&self) -> usize {
        if Arc::ptr_eq(&self.ring, &self.ring_digest.bytes) {
            0
        } else {
            self.ring_digest.bytes.len()
        }
    }
    pub fn retained_bytes(&self) -> usize {
        RING_BYTES
            + std::mem::size_of::<Self>()
            + self.stale_ring_digest_bytes()
            + self.cells.iter().map(cell_bytes).sum::<usize>()
            + self.partial.len() * 4
            + self.partial_origins.len() * std::mem::size_of::<PcmOrigin>()
            + self.pending_return.as_ref().map_or(0, |block| {
                block.pcm.len() * 4 + block.origins.len() * std::mem::size_of::<PcmOrigin>()
            })
            + self
                .ring_origins
                .iter()
                .map(|write| {
                    std::mem::size_of::<RingWrite>()
                        + write.origins.len() * std::mem::size_of::<PcmOrigin>()
                })
                .sum::<usize>()
    }
    pub fn validate(&self) -> io::Result<()> {
        if self.identity.version != VERSION
            || self.identity.bytes as usize > SOURCE_LIMIT
            || self.identity.frame_count == 0
            || self.identity.frame_count as usize > FRAME_INDEX_LIMIT
            || self.identity.final_samples == 0
            || self.identity.final_samples > 1024
            || self.identity.loop_samples >= 1024
        {
            return Err(invalid("SAC work identity/header bounds are invalid"));
        }
        if self.cells.len() > CELL_CAPACITY
            || self.partial.len() >= BLOCK_FRAMES
            || self.ring.len() != RING_BYTES
            || self.ring_write as usize >= RING_BYTES
            || !(self.ring_write as usize).is_multiple_of(BLOCK_BYTES)
            || self.ring_read as usize >= RING_BYTES
            || !self.ring_read.is_multiple_of(4)
            || self.producer.input_end > self.identity.bytes
            || self.producer.input_end < self.producer.cursor.offset
            || self.ring_origins.len() > 24
            || self.producer.eof
                != (self.producer.cursor.finished && self.identity.loop_cursor.is_none())
        {
            return Err(invalid("SAC work mutable bounds are invalid"));
        }
        Portable::from_snapshot(self.arithmetic)?;
        Recovery::from_snapshot(self.producer.awaiting_independent);
        if self.transfer_pending
            != self
                .cells
                .iter()
                .any(|cell| cell.stage == CellStage::Transferring)
            || (self.return_submitted && self.pending_return.is_none())
        {
            return Err(invalid("SAC work transfer/return owner is inconsistent"));
        }
        for cell in &self.cells {
            if cell
                .frame
                .expanded
                .channels
                .iter()
                .any(|channel| channel.len() > 892)
                || cell.frame.expanded.entropy_bytes_consumed > 0x7fff
            {
                return Err(invalid("SAC prepared frame exceeds channel/entropy bounds"));
            }
            for channel in 0..2 {
                cell.frame.expanded.pass1_channel(channel)?;
            }
        }
        validate_origins(&self.partial_origins, self.partial.len())?;
        if let Some(block) = &self.pending_return {
            if block.pcm.len() != BLOCK_FRAMES {
                return Err(invalid("SAC returned block is not 1024 frames"));
            }
            validate_origins(&block.origins, BLOCK_FRAMES)?;
        }
        for write in &self.ring_origins {
            if write.offset as usize >= RING_BYTES
                || !(write.offset as usize).is_multiple_of(BLOCK_BYTES)
            {
                return Err(invalid("SAC ring provenance offset is invalid"));
            }
            validate_origins(&write.origins, BLOCK_FRAMES)?;
        }
        if self.ring_digest.bytes.len() != RING_BYTES
            || self
                .retained_bytes()
                .saturating_sub(self.digest_cache_retained_bytes())
                > CHECKPOINT_LIMIT
        {
            return Err(invalid("SAC checkpoint exceeds 192 KiB"));
        }
        Ok(())
    }
    fn accept_return(&mut self, receipt: &mut WorkReceipt) -> io::Result<()> {
        if !self.return_submitted {
            return Err(invalid("SAC return acknowledgement has no admitted block"));
        }
        let half = self.ring_write as usize / HALF_BYTES;
        if self.half_ready[half] {
            return Ok(());
        }
        let block = self
            .pending_return
            .take()
            .ok_or_else(|| invalid("SAC return block is absent"))?;
        let ring = Arc::make_mut(&mut self.ring);
        let base = self.ring_write as usize;
        for (sample, pair) in block.pcm.iter().enumerate() {
            let chunk = sample / 256;
            let within = sample % 256;
            let left = base + chunk * 1024 + within * 2;
            ring[left..left + 2].copy_from_slice(&pair[0].to_le_bytes());
            ring[left + 512..left + 514].copy_from_slice(&pair[1].to_le_bytes());
        }
        self.ring_digest = RingDigest::new(Arc::clone(&self.ring));
        self.ring_origins
            .retain(|write| write.offset != self.ring_write);
        self.ring_origins.push(RingWrite {
            offset: self.ring_write,
            origins: block.origins,
        });
        self.ring_origins.sort_by_key(|write| write.offset);
        self.ring_write = ((base + BLOCK_BYTES) % RING_BYTES) as u32;
        if self.ring_write as usize == HALF_BYTES {
            self.half_ready[0] = true;
            if !self.first_on {
                self.first_on = true;
            }
        } else if self.ring_write == 0 {
            self.half_ready[1] = true;
        }
        self.full_returns = self
            .full_returns
            .checked_add(1)
            .ok_or_else(|| invalid("SAC full return counter overflow"))?;
        self.return_submitted = false;
        receipt.kind = WorkReceiptKind::Returned;
        receipt.frames = BLOCK_FRAMES as u32;
        receipt.pcm_hash = Some(pcm_hash(&block.pcm));
        Ok(())
    }
    fn dma_read(&mut self, frames: u32, receipt: &mut WorkReceipt) -> io::Result<Vec<RingRead>> {
        if frames > 1024 {
            return Err(invalid("SAC DMA credit exceeds bounded frame count"));
        }
        if !self.first_on || frames == 0 {
            return Ok(Vec::new());
        }
        let mut left = frames as usize;
        let mut output = Vec::new();
        while left != 0 {
            let before = self.ring_read;
            let frame = before as usize / 4;
            let until_half = (HALF_BYTES - (before as usize % HALF_BYTES)) / 4;
            let until_block = BLOCK_FRAMES - (frame % BLOCK_FRAMES);
            let count = left.min(until_half).min(until_block).min(BLOCK_FRAMES);
            let block_start = (before as usize / BLOCK_BYTES * BLOCK_BYTES) as u32;
            let origins = self
                .ring_origins
                .iter()
                .find(|write| write.offset == block_start)
                .map(|write| &write.origins);
            let mut pcm = Vec::with_capacity(count);
            for offset in 0..count {
                let sample = frame + offset;
                let chunk = sample / 256;
                let within = sample % 256;
                let byte = chunk * 1024 + within * 2;
                pcm.push([
                    i16::from_le_bytes([self.ring[byte], self.ring[byte + 1]]),
                    i16::from_le_bytes([self.ring[byte + 512], self.ring[byte + 513]]),
                ]);
            }
            let local = frame % BLOCK_FRAMES;
            let mut provenance = Vec::new();
            if let Some(origins) = origins {
                for origin in origins {
                    let start = (origin.start as usize).max(local);
                    let end = (origin.start as usize + origin.frames as usize).min(local + count);
                    if end > start {
                        provenance.push(PcmOrigin {
                            origin: origin.origin.clone(),
                            start: (start - local) as u16,
                            frames: (end - start) as u16,
                        });
                    }
                }
            } else {
                provenance.push(PcmOrigin {
                    origin: None,
                    start: 0,
                    frames: count as u16,
                });
            }
            self.ring_read = ((before as usize + count * 4) % RING_BYTES) as u32;
            output.push(RingRead {
                ring_before: before,
                ring_after: self.ring_read,
                source_frame_start: self.source_frames_read,
                pcm: pcm.into(),
                origins: provenance,
            });
            self.source_frames_read = self
                .source_frames_read
                .checked_add(count as u64)
                .ok_or_else(|| invalid("SAC DMA source-frame counter overflow"))?;
            left -= count;
            if count == until_half {
                // Csd 0x1770 samples BlockTransStatus after the actual half
                // switch, frees the opposite half and checks the new half.
                let entered = self.ring_read as usize / HALF_BYTES;
                self.half_ready[1 - entered] = false;
                if !self.half_ready[entered] {
                    return Err(unsupported(
                        "SAC AutoDMA entered an unready output half (native underrun retirement unqualified)",
                    ));
                }
            }
        }
        receipt.kind = WorkReceiptKind::DmaRead;
        receipt.frames = frames;
        Ok(output)
    }
    pub fn digest(&self) -> [u8; 32] {
        let mut sha = Sha256::new();
        self.fold_digest(&mut sha);
        sha.finish()
    }
    pub fn fold_digest(&self, sha: &mut Sha256) {
        sha.update(b"sac-work-checkpoint-v1\0");
        self.identity.fold_digest(sha);
        fold_producer(&self.producer, sha);
        sha.update(&(self.cells.len() as u32).to_le_bytes());
        for cell in &self.cells {
            fold_cell(cell, sha);
        }
        for channel in &self.synthesis.channels {
            for vector in channel {
                for word in vector {
                    sha.update(&word.to_le_bytes());
                }
            }
        }
        sha.update(&[
            self.arithmetic.signs,
            self.arithmetic.lanes,
            self.transfer_pending as u8,
            self.return_submitted as u8,
            self.first_on as u8,
        ]);
        sha.update(&pcm_hash(&self.partial));
        fold_origins(&self.partial_origins, sha);
        sha.update(&[self.pending_return.is_some() as u8]);
        if let Some(block) = &self.pending_return {
            sha.update(&pcm_hash(&block.pcm));
            fold_origins(&block.origins, sha);
        }
        sha.update(&self.ring_digest.for_ring(&self.ring));
        for value in [self.ring_write, self.ring_read] {
            sha.update(&value.to_le_bytes());
        }
        sha.update(&[self.half_ready[0] as u8, self.half_ready[1] as u8]);
        for value in [
            self.full_returns,
            self.source_frames_read,
            self.next_frame,
            self.next_receipt,
        ] {
            sha.update(&value.to_le_bytes());
        }
        sha.update(&(self.ring_origins.len() as u32).to_le_bytes());
        for write in &self.ring_origins {
            sha.update(&write.offset.to_le_bytes());
            fold_origins(&write.origins, sha);
        }
    }
}

// The checkpoint's owned proof handles ordinary lower work without a lookup.
// Imported/replaced public rings can lack that proof; reuse their 96 KiB byte
// hash across predecessor/candidate checks without changing portable digests.
// Weak owners prevent address reuse and make Arc::make_mut detach before a
// write, including a caller mutating the public ring with no other strong owner.
// Four entries cover predecessor/candidate rings; retention is bounded per
// worker and does not grow with playback or the number of saved checkpoints.
thread_local! {
    static RING_DIGESTS: RefCell<Vec<(Weak<[u8]>, [u8; 32])>> = const { RefCell::new(Vec::new()) };
}

fn ring_digest(ring: &Arc<[u8]>) -> [u8; 32] {
    RING_DIGESTS.with_borrow_mut(|entries| {
        if let Some(digest) = entries.iter().find_map(|(bytes, digest)| {
            bytes
                .upgrade()
                .filter(|bytes| Arc::ptr_eq(bytes, ring))
                .map(|_| *digest)
        }) {
            return digest;
        }
        entries.retain(|(bytes, _)| bytes.strong_count() != 0);
        if entries.len() == 4 {
            entries.remove(0);
        }
        let digest = hash(ring);
        entries.push((Arc::downgrade(ring), digest));
        digest
    })
}

#[derive(Clone, Debug)]
pub enum WorkRequest {
    FillInput { bytes: u32 },
    Prepare { parameters: FrameParameters },
    BeginTransfer,
    CompleteTransfer,
    Reconstruct,
    SubmitReturn,
    AcceptReturn,
    DmaRead { frames: u32 },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkReceiptKind {
    Blocked,
    InputFilled,
    Prepared,
    TransferSubmitted,
    TransferCompleted,
    Reconstructed,
    ReturnSubmitted,
    Returned,
    DmaRead,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkReceipt {
    pub serial: u64,
    pub kind: WorkReceiptKind,
    pub sequence: Option<u16>,
    pub physical_bytes: u32,
    pub entropy_bytes: u32,
    pub frames: u32,
    pub before: [u8; 32],
    pub after: [u8; 32],
    pub pcm_hash: Option<[u8; 32]>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RingRead {
    pub ring_before: u32,
    pub ring_after: u32,
    pub source_frame_start: u64,
    pub pcm: Arc<[[i16; 2]]>,
    pub origins: Vec<PcmOrigin>,
}
#[derive(Clone, Debug)]
pub struct WorkStep {
    pub next: Checkpoint,
    pub receipt: WorkReceipt,
    pub output: Vec<RingRead>,
}

pub fn pcm_hash(pcm: &[[i16; 2]]) -> [u8; 32] {
    let mut sha = Sha256::new();
    for pair in pcm {
        for value in pair {
            sha.update(&value.to_le_bytes());
        }
    }
    sha.finish()
}
fn cell_bytes(cell: &FrameCell) -> usize {
    std::mem::size_of::<FrameCell>()
        + cell
            .frame
            .expanded
            .channels
            .iter()
            .map(|v| v.len() * 2)
            .sum::<usize>()
}
fn producer_bytes(saved: &ProducerCheckpoint) -> usize {
    std::mem::size_of::<ProducerCheckpoint>() + saved.cells.iter().map(cell_bytes).sum::<usize>()
}
fn validate_origins(origins: &[PcmOrigin], frames: usize) -> io::Result<()> {
    if origins.len() > CELL_CAPACITY + 1 {
        return Err(invalid("SAC PCM provenance exceeds bounded origins"));
    }
    let mut end = 0;
    for origin in origins {
        if origin.start as usize != end || origin.frames == 0 {
            return Err(invalid("SAC PCM provenance has a gap/overlap"));
        }
        end += origin.frames as usize;
    }
    if end != frames {
        return Err(invalid(
            "SAC PCM provenance does not cover its owned window",
        ));
    }
    Ok(())
}
fn fold_cursor(cursor: StreamCursor, sha: &mut Sha256) {
    sha.update(&cursor.offset.to_le_bytes());
    sha.update(&[cursor.finished as u8]);
}
fn fold_producer(p: &ProducerState, sha: &mut Sha256) {
    fold_cursor(p.cursor, sha);
    for channel in p.entropy {
        for value in channel {
            sha.update(&value.to_le_bytes());
        }
    }
    sha.update(&[p.awaiting_independent as u8, p.loop_next as u8, p.eof as u8]);
    sha.update(&p.loop_cycle.to_le_bytes());
    sha.update(&p.input_end.to_le_bytes());
}
fn fold_cell(cell: &FrameCell, sha: &mut Sha256) {
    cell.frame.identity.fold_digest(sha);
    fold_origin(&cell.frame.origin, sha);
    fold_cursor(cell.frame.before, sha);
    fold_cursor(cell.frame.after, sha);
    sha.update(&[cell.stage as u8]);
    sha.update(&cell.frame.parameters.gain.to_le_bytes());
    for value in cell
        .frame
        .parameters
        .pass1_entry_vf1
        .iter()
        .chain(&cell.frame.parameters.pass3_entry_vf2)
        .flatten()
    {
        sha.update(&value.to_le_bytes());
    }
    sha.update(&cell.frame.physical_bytes.to_le_bytes());
    sha.update(&(cell.frame.expanded.entropy_bytes_consumed as u64).to_le_bytes());
    for channel in &cell.frame.expanded.channels {
        sha.update(&(channel.len() as u32).to_le_bytes());
        for value in channel {
            sha.update(&value.to_le_bytes());
        }
    }
}
fn fold_origin(origin: &FrameOrigin, sha: &mut Sha256) {
    origin.identity.fold_digest(sha);
    sha.update(&origin.serial.to_le_bytes());
    sha.update(&origin.sequence.to_le_bytes());
    sha.update(&origin.loop_cycle.to_le_bytes());
    sha.update(&[origin.marker as u8]);
}
fn fold_origins(origins: &[PcmOrigin], sha: &mut Sha256) {
    sha.update(&(origins.len() as u32).to_le_bytes());
    for origin in origins {
        sha.update(&origin.start.to_le_bytes());
        sha.update(&origin.frames.to_le_bytes());
        sha.update(&[origin.origin.is_some() as u8]);
        if let Some(frame) = &origin.origin {
            fold_origin(frame, sha);
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/sac/work/tests.rs"]
mod tests;
