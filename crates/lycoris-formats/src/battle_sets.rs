//! Counted item/tactics attack sets. APT extends the shared APC header by eight bytes.
use crate::{
    apc::{ApcCounts, ApcLimits, ApcSet},
    reader::Reader,
};
use std::{collections::BTreeSet, io};

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BattleSetKind {
    Item,
    Tactics,
}

/// APT_SET_HEAD +0x10..+0x18, retained independently of the shared APC header.
/// USA AttachTactics (0x385C00) starts APC_ONE_DATA at set +0x18.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TacticsMetadata {
    pub cost: u8,
    pub value_11: u8,
    pub value_12: u8,
    pub value_13: u8,
    pub lifetime_seconds: u16,
    pub flags: u16,
}

impl TacticsMetadata {
    pub fn lifetime_frames(self) -> f32 {
        if self.lifetime_seconds == u16::MAX {
            f32::MAX
        } else {
            f32::from(self.lifetime_seconds) * 60.0
        }
    }

    pub fn runtime_flags(self) -> u16 {
        self.flags | 0x0400
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BattleSetFile {
    pub version: u32,
    pub kind: BattleSetKind,
    sets: Vec<ApcSet>,
    tactics: Vec<TacticsMetadata>,
    counts: ApcCounts,
}

impl BattleSetFile {
    pub fn parse(bytes: &[u8], kind: BattleSetKind, limits: ApcLimits) -> io::Result<Self> {
        let reader = Reader::new(bytes);
        let header = reader
            .bytes(0, 12)
            .map_err(|_| invalid("truncated battle set file header"))?;
        let (magic, version_id) = match kind {
            BattleSetKind::Item => (&b"0IPA"[..], 0x102),
            BattleSetKind::Tactics => (&b"0TPA"[..], 0x105),
        };
        if &header[..4] != magic {
            return Err(invalid("wrong battle set file magic"));
        }
        let version = reader.u32(4).map_err(|error| invalid(error.to_string()))?;
        if version >> 8 != version_id {
            return Err(invalid("unsupported battle set file version"));
        }
        let count = usize::from(reader.u16(8).map_err(|error| invalid(error.to_string()))?);
        let mut counts = ApcCounts {
            groups: 0,
            sets: count,
            parameters: 0,
        };
        limits.remaining(counts)?;
        let mut sets = Vec::new();
        sets.try_reserve_exact(count).map_err(io::Error::other)?;
        let mut tactics = Vec::new();
        if kind == BattleSetKind::Tactics {
            tactics.try_reserve_exact(count).map_err(io::Error::other)?;
        }
        let mut seen = BTreeSet::new();
        let mut at = 12usize;
        for index in 0..count {
            let tail = bytes
                .get(at..)
                .ok_or_else(|| invalid("battle set offset outside file"))?;
            let parameter_offset = if kind == BattleSetKind::Tactics {
                24
            } else {
                16
            };
            if kind == BattleSetKind::Tactics {
                let extension = tail
                    .get(16..24)
                    .ok_or_else(|| invalid("truncated APT set header extension"))?;
                tactics.push(TacticsMetadata {
                    cost: extension[0],
                    value_11: extension[1],
                    value_12: extension[2],
                    value_13: extension[3],
                    lifetime_seconds: u16::from_le_bytes([extension[4], extension[5]]),
                    flags: u16::from_le_bytes([extension[6], extension[7]]),
                });
            }
            let (set, consumed) = ApcSet::parse_with_parameter_offset(
                tail,
                limits.remaining(counts)?.parameters,
                parameter_offset,
            )
            .map_err(|error| invalid(format!("battle set {index}: {error}")))?;
            if !seen.insert(set.id) {
                return Err(invalid(format!("duplicate battle set ID {}", set.id)));
            }
            counts.parameters = counts
                .parameters
                .checked_add(set.parameters().len())
                .ok_or_else(|| invalid("battle set parameter count overflow"))?;
            at = at
                .checked_add(consumed)
                .ok_or_else(|| invalid("battle set offset overflow"))?;
            sets.push(set);
        }
        Ok(Self {
            version,
            kind,
            sets,
            tactics,
            counts,
        })
    }

    pub fn sets(&self) -> &[ApcSet] {
        &self.sets
    }
    pub fn set(&self, id: u16) -> Option<&ApcSet> {
        self.sets.iter().find(|set| set.id == id)
    }
    pub fn counts(&self) -> ApcCounts {
        self.counts
    }

    pub fn tactics_metadata(&self, id: u16) -> Option<&TacticsMetadata> {
        self.sets
            .iter()
            .position(|set| set.id == id)
            .and_then(|index| self.tactics.get(index))
    }
}

#[cfg(test)]
#[path = "../tests/unit/battle_sets/tests.rs"]
mod tests;
