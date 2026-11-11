//! Replace one Kods member deep inside a disc file and rebuild every
//! container around it, using the same addresses as [`crate::vfs`].
//!
//! The unit of replacement is a whole member as a Kods lists it: an entity
//! entry (`1207#0.1`, listed by disc 5's tables) or an internal slot at any
//! depth (`1207#0.1/1`, the model package), as stored or decompressed
//! (`1207#0.1/1~0`, re-encoded with the stored block's mode). Nothing inside
//! a member is edited: a segment chain (`:n`) is replaced only as the whole
//! member that holds it (user decision, 2026-11-11), so a model's meshes,
//! modifiers and scene tree always travel together.
//!
//! Replacing rebuilds, inside out: the SLZ chain (only the changed block is
//! re-encoded), the Kods (later members move), the entity file (later entries
//! and kinds move) and disc 5 (the entity's tables, its group table's SLZ
//! block and disc 5's own Kods). Untouched bytes stay as they were.
use crate::{
    datacenter,
    datacenter_writer::{self, DataCenterWriter},
    kods::{self, Kods},
    slz,
    source::AssetSource,
    vfs::{Address, Step},
};
use lycoris_core::DiskIndex;
use std::{collections::BTreeMap, io};

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

const BLOCK_LIMIT: usize = 1024;

fn segment_refused() -> io::Error {
    invalid(
        "a chain segment is not replaced on its own; replace the Kods member that holds the chain",
    )
}

/// `data` with the piece at `steps` replaced by `piece`, every container on
/// the way rebuilt. `piece` is what [`crate::vfs::Vfs::read_prepared`] reads
/// at that address, with one difference for an internal Kods slot: the piece
/// is the member alone (up to the next member), not the rest of the buffer.
/// A segment step (`:n`) is refused.
pub fn replace_nested(
    data: &[u8],
    steps: &[Step],
    piece: &[u8],
    limit: usize,
) -> io::Result<Vec<u8>> {
    let Some((step, rest)) = steps.split_first() else {
        return Ok(piece.to_vec());
    };
    match *step {
        Step::Internal(slot) => {
            if data.get(..4) != Some(b"Kods") {
                return Err(invalid("missing internal Kods slot"));
            }
            let kods = Kods::parse(data, 0)?;
            let slice = kods
                .internal_slices()?
                .into_iter()
                .find(|slice| slice.slot == slot)
                .ok_or_else(|| invalid("missing internal Kods slot"))?;
            let member = &data[slice.offset..slice.offset + slice.bytes];
            let rebuilt = replace_nested(member, rest, piece, limit)?;
            kods::replace_members(data, &[(slot, rebuilt)])
        }
        Step::Decompress(block) => {
            if slz::stream_runs_past(data, BLOCK_LIMIT) {
                return Err(invalid(
                    "SLZ chain runs past its member; its bytes are not all known",
                ));
            }
            let blocks = slz::decode_chain(data, limit, BLOCK_LIMIT)?;
            let raw = blocks
                .get(block)
                .ok_or_else(|| invalid("missing compressed block"))?;
            let rebuilt = replace_nested(raw, rest, piece, limit)?;
            slz::rebuild_chain(data, &[(block, rebuilt)], BLOCK_LIMIT)
        }
        Step::Segment(_) => Err(segment_refused()),
    }
}

/// The member bytes an internal Kods step addresses: the slot's offset up to
/// the next distinct member, as [`replace_nested`] takes them.
pub fn read_nested(data: &[u8], steps: &[Step], limit: usize) -> io::Result<Vec<u8>> {
    let Some((step, rest)) = steps.split_first() else {
        return Ok(data.to_vec());
    };
    match *step {
        Step::Internal(slot) => {
            if data.get(..4) != Some(b"Kods") {
                return Err(invalid("missing internal Kods slot"));
            }
            let slice = Kods::parse(data, 0)?
                .internal_slices()?
                .into_iter()
                .find(|slice| slice.slot == slot)
                .ok_or_else(|| invalid("missing internal Kods slot"))?;
            read_nested(&data[slice.offset..slice.offset + slice.bytes], rest, limit)
        }
        Step::Decompress(block) => {
            let blocks = slz::decode_chain(data, limit, BLOCK_LIMIT)?;
            let raw = blocks
                .get(block)
                .ok_or_else(|| invalid("missing compressed block"))?;
            read_nested(raw, rest, limit)
        }
        Step::Segment(_) => Err(segment_refused()),
    }
}

/// Replace the piece at `address` and return every disc file that changes:
/// the addressed file, and disc 5 when the address goes through an entity
/// file's datacenter entry. `source` may already serve earlier rebuilds, so
/// several replacements apply one after another.
///
/// Whole kind regions (`1207#0` without an entry) cannot be replaced, and
/// files outside the entity ranges take no `#` part, as [`crate::vfs`] reads.
pub fn replace_at(
    source: &dyn AssetSource,
    address: &Address,
    piece: &[u8],
    limit: usize,
) -> io::Result<BTreeMap<DiskIndex, Vec<u8>>> {
    let size = source.size(address.disk)?;
    if size > limit as u64 {
        return Err(invalid("disc file exceeds byte budget"));
    }
    let file = source.read_range(address.disk, 0, size)?;
    let Some((kind, entry)) = address.region else {
        let rebuilt = replace_nested(&file, &address.steps, piece, limit)?;
        return Ok(BTreeMap::from([(address.disk, rebuilt)]));
    };
    let entry = entry.ok_or_else(|| invalid("a whole kind region cannot be replaced"))?;
    let entity = datacenter::entity_for_disk(address.disk)
        .ok_or_else(|| invalid("disk file is not an entity archive"))?;
    let index_size = source.size(DiskIndex(5))?;
    let index = source.read_range(DiskIndex(5), 0, index_size)?;
    let mut center = DataCenterWriter::new(index, limit)?;
    let tables = center
        .entity_tables(entity)?
        .ok_or_else(|| invalid("missing datacenter region"))?;
    let (_, spans) = datacenter_writer::spans(&tables, size)?;
    let span = spans
        .iter()
        .find(|span| span.kind == kind && span.entry == entry)
        .ok_or_else(|| invalid("missing datacenter entry"))?;
    let member = &file[span.start as usize..span.end as usize];
    let rebuilt_entry = replace_nested(member, &address.steps, piece, limit)?;
    let rebuilt =
        datacenter_writer::replace_entries(&file, &tables, &[(kind, entry, rebuilt_entry)])?;
    let tables_changed = rebuilt.tables != tables;
    center.set_entity_tables(entity, &rebuilt.tables)?;
    let mut files = BTreeMap::from([(address.disk, rebuilt.file)]);
    // Disc 5 changes only when the entity's layout moved.
    if tables_changed {
        files.insert(DiskIndex(5), center.to_bytes()?);
    }
    Ok(files)
}
