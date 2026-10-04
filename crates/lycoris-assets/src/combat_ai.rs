//! All algorithm lists for a roster are prepared before Run, including selector
//! zero and every possible BctChoice result. Runtime selection performs no I/O.
use crate::combat_data::{SourceBudget, decode_block_zero, invalid};
use lycoris_formats::{
    bcb::{BcbCounts, BcbFile, BcbLimits},
    datacenter::{DataCenter, entity_lookup},
    revision::SourceRevision,
    source::AssetSource,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    sync::Arc,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CombatAiLimits {
    pub read_bytes: usize,
    pub decoded_bytes: usize,
    /// DataCenter independently bounds its encoded index and each of five groups.
    pub index_bytes: usize,
    pub characters: usize,
    pub scripts: usize,
    /// Counts are aggregate over distinct source spans; bytes caps each script.
    pub bcb: BcbLimits,
}

impl Default for CombatAiLimits {
    fn default() -> Self {
        Self {
            read_bytes: 64 * 1024 * 1024,
            decoded_bytes: 64 * 1024 * 1024,
            index_bytes: 8 * 1024 * 1024,
            characters: 1024,
            scripts: 4096,
            bcb: BcbLimits {
                globals: 65_536,
                states: 262_144,
                steps: 1_048_576,
                ..BcbLimits::default()
            },
        }
    }
}

pub struct PreparedCombatAi {
    revision: SourceRevision,
    programs: BTreeMap<(u16, u16), Arc<BcbFile>>,
    counts: BcbCounts,
    read_bytes: usize,
    decoded_bytes: usize,
}

impl PreparedCombatAi {
    pub fn load(
        source: &dyn AssetSource,
        characters: &[u16],
        limits: CombatAiLimits,
    ) -> io::Result<Self> {
        if characters.len() > limits.characters {
            return Err(invalid("combat AI character budget exceeded"));
        }
        let revision = source.revision()?;
        let budget = SourceBudget::new(source, limits.read_bytes);
        let mut centre = DataCenter::load(&budget, limits.index_bytes)?;
        let mut programs = BTreeMap::new();
        let mut spans: BTreeMap<(u32, u64, u64), Arc<BcbFile>> = BTreeMap::new();
        let mut decoded_bytes = 0usize;
        let mut counts = BcbCounts::default();
        for character in characters.iter().copied().collect::<BTreeSet<_>>() {
            let Some(location) = entity_lookup(u32::from(character)) else {
                continue;
            };
            let size = match budget.size(location.disk) {
                Ok(size) => size,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            for region in centre.regions(u32::from(character), size)? {
                if region.kind != 8 {
                    continue;
                }
                for entry in region.entries {
                    if entry.bytes == 0 {
                        continue;
                    }
                    let list = u16::try_from(entry.slot)
                        .map_err(|_| invalid("combat algorithm list exceeds u16"))?;
                    if programs.len() >= limits.scripts {
                        return Err(invalid("combat AI script budget exceeded"));
                    }
                    let span = (location.disk.0, entry.offset, entry.bytes);
                    let program = match spans.get(&span) {
                        Some(program) => program.clone(),
                        None => {
                            let raw =
                                budget.read_range(location.disk, entry.offset, entry.bytes)?;
                            let remaining =
                                limits.decoded_bytes.checked_sub(decoded_bytes).ok_or_else(
                                    || invalid("combat AI aggregate decoded byte budget exceeded"),
                                )?;
                            let bytes = decode_block_zero(&raw, remaining.min(limits.bcb.bytes))?;
                            let mut parser_limits = limits.bcb.remaining(counts)?;
                            parser_limits.bytes = remaining.min(parser_limits.bytes);
                            let file =
                                BcbFile::from_owned(bytes, parser_limits).map_err(|error| {
                                    invalid(format!(
                                        "character {character} algorithm {list}: {error}"
                                    ))
                                })?;
                            decoded_bytes = decoded_bytes
                                .checked_add(file.bytes().len())
                                .ok_or_else(|| invalid("combat AI decoded byte count overflow"))?;
                            counts = counts.checked_add(file.counts())?;
                            let program = Arc::new(file);
                            spans.insert(span, program.clone());
                            program
                        }
                    };
                    programs.insert((character, list), program);
                }
            }
        }
        source.validate_revision(&revision)?;
        Ok(Self {
            revision,
            programs,
            counts,
            read_bytes: budget.bytes_read(),
            decoded_bytes,
        })
    }

    pub fn revision(&self) -> &SourceRevision {
        &self.revision
    }
    pub fn get(&self, character: u16, list: u16) -> Option<Arc<BcbFile>> {
        self.programs.get(&(character, list)).cloned()
    }
    pub fn programs(&self) -> impl Iterator<Item = ((u16, u16), Arc<BcbFile>)> + '_ {
        self.programs
            .iter()
            .map(|(&key, program)| (key, program.clone()))
    }
    pub fn counts(&self) -> BcbCounts {
        self.counts
    }
    pub fn script_count(&self) -> usize {
        self.programs.len()
    }
    pub fn read_bytes(&self) -> usize {
        self.read_bytes
    }
    pub fn decoded_bytes(&self) -> usize {
        self.decoded_bytes
    }
}

#[cfg(test)]
#[path = "../tests/unit/combat_ai/tests.rs"]
mod tests;
