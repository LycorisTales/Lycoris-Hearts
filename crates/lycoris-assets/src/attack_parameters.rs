//! Preparation-owned attack archive. Lookups do not read or decompress game files.
use lycoris_formats::{
    apc::{ApcCounts, ApcFile, ApcGroup, ApcLimits, TECHNIQUE_DATA_FILE},
    kods::Kods,
    revision::SourceRevision,
    slz,
    source::AssetSource,
};
use std::{borrow::Cow, collections::BTreeMap, io};

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttackPreparationLimits {
    pub read_bytes: usize,
    /// Aggregate output of the outer archive and every distinct inner member.
    pub decoded_bytes: usize,
    pub slots: usize,
    /// Aggregate parsed counts across distinct members, with aliases counted once.
    pub apc: ApcLimits,
}

impl Default for AttackPreparationLimits {
    fn default() -> Self {
        Self {
            read_bytes: 8 * 1024 * 1024,
            decoded_bytes: 4 * 1024 * 1024,
            slots: 65_535,
            apc: ApcLimits::default(),
        }
    }
}

pub struct PreparedAttackParameters {
    revision: SourceRevision,
    slots: Vec<Option<usize>>,
    members: Vec<ApcFile>,
    counts: ApcCounts,
    decoded_bytes: usize,
    live_slots: usize,
}

impl PreparedAttackParameters {
    /// USA LoadTechniqueData (0x2A9800): disc 183, SLZ block zero -> Kods ->
    /// member SLZ block zero -> 0CPA. Source identity is checked before publication.
    pub fn load(source: &dyn AssetSource, limits: AttackPreparationLimits) -> io::Result<Self> {
        let revision = source.revision()?;
        let file = TECHNIQUE_DATA_FILE;
        let size = source.size(file)?;
        if size > limits.read_bytes as u64 {
            return Err(invalid("attack parameter source budget exceeded"));
        }
        let raw = source.read_range(file, 0, size)?;
        if raw.len() as u64 != size {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "attack parameter source short read",
            ));
        }
        let archive = decode_block_zero(&raw, limits.decoded_bytes)?;
        let mut decoded_bytes = archive.len();
        let kods = Kods::parse(&archive, 0)?;
        if kods.count > limits.slots {
            return Err(invalid("attack parameter slot budget exceeded"));
        }
        let slices = kods.internal_slices()?;
        let live_slots = slices.len();
        let mut slots = Vec::new();
        slots
            .try_reserve_exact(kods.count)
            .map_err(io::Error::other)?;
        slots.resize(kods.count, None);
        let mut members = Vec::new();
        let mut by_offset = BTreeMap::new();
        let mut counts = ApcCounts::default();
        for slice in slices {
            let member = match by_offset.get(&slice.offset).copied() {
                Some(member) => member,
                None => {
                    let remaining_output = limits
                        .decoded_bytes
                        .checked_sub(decoded_bytes)
                        .ok_or_else(|| invalid("attack parameter output budget exceeded"))?;
                    let end = slice
                        .offset
                        .checked_add(slice.bytes)
                        .ok_or_else(|| invalid("attack parameter member extent overflow"))?;
                    let encoded = archive
                        .get(slice.offset..end)
                        .ok_or_else(|| invalid("attack parameter member exceeds archive"))?;
                    let bytes = decode_block_zero(encoded, remaining_output)?;
                    let apc = ApcFile::parse(&bytes, limits.apc.remaining(counts)?)
                        .map_err(|error| invalid(format!("attack slot {}: {error}", slice.slot)))?;
                    counts = counts.checked_add(apc.counts())?;
                    decoded_bytes = decoded_bytes
                        .checked_add(bytes.len())
                        .ok_or_else(|| invalid("attack parameter decoded extent overflow"))?;
                    let member = members.len();
                    members.try_reserve(1).map_err(io::Error::other)?;
                    members.push(apc);
                    by_offset.insert(slice.offset, member);
                    member
                }
            };
            let slot = slots
                .get_mut(slice.slot)
                .ok_or_else(|| invalid("attack parameter Kods slot outside table"))?;
            *slot = Some(member);
        }
        source.validate_revision(&revision)?;
        Ok(Self {
            revision,
            slots,
            members,
            counts,
            decoded_bytes,
            live_slots,
        })
    }

    pub fn revision(&self) -> &SourceRevision {
        &self.revision
    }

    pub fn slot_count(&self) -> usize {
        self.slots.len()
    }

    pub fn live_slot_count(&self) -> usize {
        self.live_slots
    }

    pub fn member_count(&self) -> usize {
        self.members.len()
    }

    pub fn counts(&self) -> ApcCounts {
        self.counts
    }

    pub fn decoded_bytes(&self) -> usize {
        self.decoded_bytes
    }

    /// The BTLATTACKPARAM_TAG's first u16 addresses this original Kods slot.
    pub fn member(&self, slot: usize) -> Option<&ApcFile> {
        self.slots
            .get(slot)
            .copied()
            .flatten()
            .and_then(|member| self.members.get(member))
    }

    pub fn select(&self, slot: usize, keys: [u8; 3]) -> Option<&ApcGroup> {
        self.member(slot)?.select(keys)
    }
}

/// Native technique/member consumers use one compressed block, regardless of
/// next_delta. Bytes after that block include alignment or another consumer's data.
fn decode_block_zero(bytes: &[u8], limit: usize) -> io::Result<Cow<'_, [u8]>> {
    if !bytes.starts_with(b"SLZ") {
        if bytes.len() > limit {
            return Err(invalid("attack parameter output budget exceeded"));
        }
        return Ok(Cow::Borrowed(bytes));
    }
    let header = slz::Header::parse(bytes)?;
    let compressed_size = usize::try_from(header.compressed_size)
        .map_err(|_| invalid("attack compressed extent overflow"))?;
    let raw_size =
        usize::try_from(header.raw_size).map_err(|_| invalid("attack decoded extent overflow"))?;
    let end = 16usize
        .checked_add(compressed_size)
        .ok_or_else(|| invalid("attack compressed extent overflow"))?;
    let payload = bytes
        .get(16..end)
        .ok_or_else(|| invalid("attack compressed payload truncated"))?;
    Ok(Cow::Owned(slz::decode_payload(
        payload,
        header.mode,
        raw_size,
        limit,
    )?))
}

#[cfg(test)]
#[path = "../tests/unit/attack_parameters/tests.rs"]
mod tests;
