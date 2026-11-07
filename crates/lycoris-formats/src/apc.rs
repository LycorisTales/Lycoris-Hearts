//! Immutable retail attack data (`0CPA`), before the battle runtime's Attach transforms.
//!
//! USA `CBtlAttackParamManager::MakeAttackParam` (0x3846C0) reads counted groups
//! from +0x40. Group byte spans delimit their compe table, set headers and
//! 0x3C parameter records. Reserved bytes and the file's trailing suffix have
//! no interpretation here. Values named by offsets have no traced semantic name.
use crate::reader::Reader;
use lycoris_core::DiskIndex;
use std::io;

/// LoadTechniqueData's storage index, shared by folder and ISO sources.
pub const TECHNIQUE_DATA_FILE: DiskIndex = DiskIndex(183);

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ApcCounts {
    pub groups: usize,
    pub sets: usize,
    pub parameters: usize,
}

impl ApcCounts {
    pub fn checked_add(self, other: Self) -> io::Result<Self> {
        Ok(Self {
            groups: self
                .groups
                .checked_add(other.groups)
                .ok_or_else(|| invalid("APC group count overflow"))?,
            sets: self
                .sets
                .checked_add(other.sets)
                .ok_or_else(|| invalid("APC set count overflow"))?,
            parameters: self
                .parameters
                .checked_add(other.parameters)
                .ok_or_else(|| invalid("APC parameter count overflow"))?,
        })
    }
}

/// Counts may be applied to one file or shared across a prepared archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ApcLimits {
    pub groups: usize,
    pub sets: usize,
    pub parameters: usize,
}

impl Default for ApcLimits {
    fn default() -> Self {
        Self {
            groups: 4096,
            sets: 16_384,
            parameters: 65_536,
        }
    }
}

impl ApcLimits {
    pub fn remaining(self, used: ApcCounts) -> io::Result<Self> {
        Ok(Self {
            groups: self
                .groups
                .checked_sub(used.groups)
                .ok_or_else(|| invalid("APC group budget exceeded"))?,
            sets: self
                .sets
                .checked_sub(used.sets)
                .ok_or_else(|| invalid("APC set budget exceeded"))?,
            parameters: self
                .parameters
                .checked_sub(used.parameters)
                .ok_or_else(|| invalid("APC parameter budget exceeded"))?,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ApcAddEffect {
    pub id: u32,
    /// Retained as a word; the effect type determines its eventual interpretation.
    pub value: u32,
}

impl ApcAddEffect {
    pub fn is_active(self) -> bool {
        self.id != 0 && self.id != u32::MAX
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ApcParameter {
    pub index: u8,
    pub value_01: u8,
    pub flags: u8,
    pub hit_effect_number: u8,
    pub hit_effect_character: u16,
    /// Attach negates this angle after converting it to radians.
    pub direction_degrees: u16,
    /// 0xFFFF becomes 1.0e9; other values are clamped to at least 0.1 by Attach.
    pub reach: u16,
    pub angle_degrees: u16,
    /// 0xFFFF becomes f32::MAX (once per victim), rather than a literal timer.
    pub rehit_lock_frames: u16,
    pub value_0e: u8,
    /// Native damage math has a default branch, so unknown values stay addressable.
    pub damage_type: u8,
    /// Attach computes min(value, 10.0) * 20.0.
    pub value_10: f32,
    pub power: f32,
    pub value_18: u16,
    pub value_1a: u16,
    /// Both empty sentinels remain visible, including their original value words.
    pub add_effects: [ApcAddEffect; 4],
}

impl ApcParameter {
    pub fn active_effects(&self) -> impl Iterator<Item = &ApcAddEffect> {
        self.add_effects.iter().filter(|effect| effect.is_active())
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ApcSet {
    pub id: u16,
    /// 5 means the direct attacker's equipment element.
    pub element: u8,
    /// Attach converts 0xFFFF to 1.0e9 and other values to f32.
    pub value_04: u16,
    /// Header +6; any nonzero class skips GetDamageValue's physical hit roll.
    pub attack_class: u8,
    pub target_filter: u8,
    pub value_08: u16,
    /// Attach forces runtime value_08 to zero when this byte is zero.
    pub value_0a: u8,
    parameters: Vec<ApcParameter>,
}

impl ApcSet {
    /// One standalone APC_SET_HEAD followed by its counted APC_ONE_DATA records.
    /// Item files use u16 IDs outside the group header's u8 set range.
    pub fn parse(bytes: &[u8], parameter_limit: usize) -> io::Result<(Self, usize)> {
        Self::parse_with_parameter_offset(bytes, parameter_limit, 16)
    }

    /// APT_SET_HEAD extends the shared sixteen-byte header by eight bytes.
    pub(crate) fn parse_with_parameter_offset(
        bytes: &[u8],
        parameter_limit: usize,
        parameter_offset: usize,
    ) -> io::Result<(Self, usize)> {
        let reader = Reader::new(bytes);
        let header = reader
            .bytes(0, 16)
            .map_err(|_| invalid("truncated APC set header"))?;
        let id = u16::from_le_bytes([header[0], header[1]]);
        let count = usize::from(header[2]);
        if count > parameter_limit {
            return Err(invalid("APC parameter budget exceeded"));
        }
        let length = count
            .checked_mul(0x3C)
            .ok_or_else(|| invalid("APC parameter extent overflow"))?;
        let records = reader
            .bytes(parameter_offset, length)
            .map_err(|_| invalid("APC set parameters exceed source"))?;
        let parameters = parse_parameters(records, count, id)?;
        let consumed = parameter_offset
            .checked_add(length)
            .ok_or_else(|| invalid("APC set extent overflow"))?;
        Ok((
            Self {
                id,
                element: header[3],
                value_04: u16::from_le_bytes([header[4], header[5]]),
                attack_class: header[6],
                target_filter: header[7],
                value_08: u16::from_le_bytes([header[8], header[9]]),
                value_0a: header[10],
                parameters,
            },
            consumed,
        ))
    }

    pub fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>().saturating_add(
            self.parameters
                .capacity()
                .saturating_mul(std::mem::size_of::<ApcParameter>()),
        )
    }

    /// Records are indexed by their declared +0 byte, not their serialized position.
    pub fn parameter(&self, index: usize) -> Option<&ApcParameter> {
        self.parameters.get(index)
    }

    pub fn parameters(&self) -> &[ApcParameter] {
        &self.parameters
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ApcGroup {
    pub keys: [u8; 3],
    pub first_set: u16,
    pub set_end: u8,
    pub compe_count: u8,
    pub combo_chain: [u8; 5],
    compe_frames: Vec<u8>,
    sets: Vec<ApcSet>,
}

impl ApcGroup {
    /// Missing set IDs between first_set and set_end are native null entries.
    pub fn set(&self, id: u16) -> Option<&ApcSet> {
        self.sets.iter().find(|set| set.id == id)
    }

    pub fn sets(&self) -> &[ApcSet] {
        &self.sets
    }

    /// The raw n*(n+1) table, without the following alignment bytes.
    pub fn compe_frames(&self) -> &[u8] {
        &self.compe_frames
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ApcRevengeData {
    /// Authored bytes retained; USA Init does not match these against a tag.
    pub keys: [u8; 3],
    pub rates: [u8; 13],
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ApcFile {
    /// The retail reader checks the upper 24 bits (0x20A), not the low byte.
    pub version: u32,
    /// Optional word at the file-relative pointer in APC_HEAD +0x0C.
    pub value_0c: Option<u32>,
    revenge: Option<ApcRevengeData>,
    groups: Vec<ApcGroup>,
    counts: ApcCounts,
}

impl ApcFile {
    pub fn parse(bytes: &[u8], limits: ApcLimits) -> io::Result<Self> {
        let reader = Reader::new(bytes);
        reader
            .bytes(0, 0x40)
            .map_err(|error| invalid(error.to_string()))?;
        if reader
            .bytes(0, 4)
            .map_err(|error| invalid(error.to_string()))?
            != b"0CPA"
        {
            return Err(invalid("missing APC 0CPA magic"));
        }
        let version = reader.u32(4).map_err(|error| invalid(error.to_string()))?;
        if version >> 8 != 0x20A {
            return Err(invalid("unsupported APC version"));
        }
        let value_offset = reader
            .u32(0x0c)
            .map_err(|error| invalid(error.to_string()))?;
        let value_0c = if value_offset == 0 {
            None
        } else {
            Some(
                reader
                    .u32(value_offset as usize)
                    .map_err(|_| invalid("APC header word exceeds source"))?,
            )
        };
        let revenge_offset = reader
            .u32(0x10)
            .map_err(|error| invalid(error.to_string()))?;
        let revenge = if revenge_offset == 0 {
            None
        } else {
            let bytes = reader
                .bytes(revenge_offset as usize, 16)
                .map_err(|_| invalid("APC revenge record exceeds source"))?;
            Some(ApcRevengeData {
                keys: bytes[..3]
                    .try_into()
                    .map_err(|_| invalid("short APC revenge keys"))?,
                rates: bytes[3..16]
                    .try_into()
                    .map_err(|_| invalid("short APC revenge rates"))?,
            })
        };
        let group_count = usize::from(reader.u16(8).map_err(|error| invalid(error.to_string()))?);
        let mut counts = ApcCounts {
            groups: group_count,
            ..ApcCounts::default()
        };
        limits.remaining(counts)?;
        let mut groups = Vec::new();
        groups
            .try_reserve_exact(group_count)
            .map_err(io::Error::other)?;
        let mut at = 0x40usize;
        for group_index in 0..group_count {
            let header = reader
                .bytes(at, 12)
                .map_err(|_| invalid(format!("truncated APC group {group_index} header")))?;
            let size = usize::from(u16::from_le_bytes([header[10], header[11]]));
            if size < 12 {
                return Err(invalid(format!(
                    "invalid APC group {group_index} byte span {size}"
                )));
            }
            let data = reader.bytes(at, size).map_err(|_| {
                invalid(format!("APC group {group_index} byte span exceeds source"))
            })?;
            groups.push(parse_group(data, group_index, limits, &mut counts)?);
            at = at
                .checked_add(size)
                .ok_or_else(|| invalid("APC group offset overflow"))?;
        }
        Ok(Self {
            version,
            value_0c,
            revenge,
            groups,
            counts,
        })
    }

    pub fn groups(&self) -> &[ApcGroup] {
        &self.groups
    }

    pub fn counts(&self) -> ApcCounts {
        self.counts
    }

    /// USA callback3B0E20 executes before group-key selection. One header
    /// record supplies all thirteen rates via Init3AE640; no key filter applies.
    pub fn revenge(&self) -> Option<&ApcRevengeData> {
        self.revenge.as_ref()
    }

    /// Owned structure and Vec capacities, excluding allocator bookkeeping.
    pub fn retained_bytes(&self) -> usize {
        let groups = self
            .groups
            .capacity()
            .saturating_mul(std::mem::size_of::<ApcGroup>());
        self.groups.iter().fold(
            std::mem::size_of::<Self>().saturating_add(groups),
            |total, group| {
                let sets = group
                    .sets
                    .capacity()
                    .saturating_mul(std::mem::size_of::<ApcSet>());
                let parameters = group.sets.iter().fold(0usize, |total, set| {
                    total.saturating_add(
                        set.parameters
                            .capacity()
                            .saturating_mul(std::mem::size_of::<ApcParameter>()),
                    )
                });
                total
                    .saturating_add(group.compe_frames.capacity())
                    .saturating_add(sets)
                    .saturating_add(parameters)
            },
        )
    }

    /// USA MakeAttackParam's ordered wildcard selection. Each specific key has
    /// its own latch: after matching one, later wildcards for that key are skipped.
    pub fn select(&self, keys: [u8; 3]) -> Option<&ApcGroup> {
        let mut selected = None;
        let mut specific = [false; 2];
        for group in &self.groups {
            if group.keys[0] != keys[0]
                || (group.keys[1] != 0 && group.keys[1] != keys[1])
                || (group.keys[2] != 0 && group.keys[2] != keys[2])
                || (specific[0] && group.keys[1] == 0)
                || (specific[1] && group.keys[2] == 0)
            {
                continue;
            }
            specific[0] |= group.keys[1] != 0;
            specific[1] |= group.keys[2] != 0;
            selected = Some(group);
        }
        selected
    }
}

fn parse_group(
    data: &[u8],
    group_index: usize,
    limits: ApcLimits,
    counts: &mut ApcCounts,
) -> io::Result<ApcGroup> {
    let reader = Reader::new(data);
    let compe_count = data[4];
    let compe_size = usize::from(compe_count) * (usize::from(compe_count) + 1);
    let aligned_compe_size = compe_size
        .checked_add(3)
        .map(|size| size & !3)
        .ok_or_else(|| invalid("APC compe table length overflow"))?;
    let table = reader.bytes(12, compe_size).map_err(|_| {
        invalid(format!(
            "APC group {group_index} compe table exceeds group byte span"
        ))
    })?;
    let mut at = 12usize
        .checked_add(aligned_compe_size)
        .ok_or_else(|| invalid("APC set offset overflow"))?;
    let first_set = reader
        .u16(at)
        .map_err(|_| invalid(format!("APC group {group_index} has no first set")))?;
    let set_end = data[3];
    if first_set >= u16::from(set_end) {
        return Err(invalid(format!(
            "invalid APC group {group_index} set range"
        )));
    }
    let mut sets = Vec::new();
    let mut seen = [false; 256];
    while at < data.len() {
        let header = reader
            .bytes(at, 16)
            .map_err(|_| invalid(format!("truncated APC group {group_index} set header")))?;
        let id = u16::from_le_bytes([header[0], header[1]]);
        if id < first_set || id >= u16::from(set_end) {
            return Err(invalid(format!(
                "APC group {group_index} set {id} outside declared range"
            )));
        }
        if seen[usize::from(id)] {
            return Err(invalid(format!(
                "duplicate APC group {group_index} set {id}"
            )));
        }
        seen[usize::from(id)] = true;
        let count = usize::from(header[2]);
        *counts = counts.checked_add(ApcCounts {
            groups: 0,
            sets: 1,
            parameters: count,
        })?;
        limits.remaining(*counts)?;
        let records_size = count
            .checked_mul(0x3C)
            .ok_or_else(|| invalid("APC parameter extent overflow"))?;
        let records_at = at
            .checked_add(16)
            .ok_or_else(|| invalid("APC parameter offset overflow"))?;
        let records = reader.bytes(records_at, records_size).map_err(|_| {
            invalid(format!(
                "APC group {group_index} set {id} parameters exceed group byte span"
            ))
        })?;
        let parameters = parse_parameters(records, count, id)?;
        sets.try_reserve(1).map_err(io::Error::other)?;
        sets.push(ApcSet {
            id,
            element: header[3],
            value_04: u16::from_le_bytes([header[4], header[5]]),
            attack_class: header[6],
            target_filter: header[7],
            value_08: u16::from_le_bytes([header[8], header[9]]),
            value_0a: header[10],
            parameters,
        });
        at = records_at
            .checked_add(records_size)
            .ok_or_else(|| invalid("APC set extent overflow"))?;
    }
    let mut compe_frames = Vec::new();
    compe_frames
        .try_reserve_exact(table.len())
        .map_err(io::Error::other)?;
    compe_frames.extend_from_slice(table);
    Ok(ApcGroup {
        keys: [data[0], data[1], data[2]],
        first_set,
        set_end,
        compe_count,
        combo_chain: [data[5], data[6], data[7], data[8], data[9]],
        compe_frames,
        sets,
    })
}

fn parse_parameters(bytes: &[u8], count: usize, set: u16) -> io::Result<Vec<ApcParameter>> {
    let mut parameters = Vec::new();
    parameters
        .try_reserve_exact(count)
        .map_err(io::Error::other)?;
    let mut seen = [false; 256];
    for data in bytes.as_chunks::<0x3C>().0 {
        let index = usize::from(data[0]);
        if index >= count {
            return Err(invalid(format!(
                "APC set {set} parameter {index} outside declared count {count}"
            )));
        }
        if seen[index] {
            return Err(invalid(format!(
                "duplicate APC set {set} parameter {index}"
            )));
        }
        seen[index] = true;
        let reader = Reader::new(data);
        let word = |at| reader.u32(at).map_err(|error| invalid(error.to_string()));
        let half = |at| reader.u16(at).map_err(|error| invalid(error.to_string()));
        let value_10 = f32::from_bits(word(0x10)?);
        let power = f32::from_bits(word(0x14)?);
        if !value_10.is_finite() || !power.is_finite() {
            return Err(invalid(format!(
                "APC set {set} parameter {index} has non-finite float"
            )));
        }
        let mut add_effects = [ApcAddEffect { id: 0, value: 0 }; 4];
        for (index, effect) in add_effects.iter_mut().enumerate() {
            *effect = ApcAddEffect {
                id: word(0x1C + index * 8)?,
                value: word(0x20 + index * 8)?,
            };
        }
        parameters.push(ApcParameter {
            index: data[0],
            value_01: data[1],
            flags: data[2],
            hit_effect_number: data[3],
            hit_effect_character: half(4)?,
            direction_degrees: half(6)?,
            reach: half(8)?,
            angle_degrees: half(10)?,
            rehit_lock_frames: half(12)?,
            value_0e: data[14],
            damage_type: data[15],
            value_10,
            power,
            value_18: half(0x18)?,
            value_1a: half(0x1A)?,
            add_effects,
        });
    }
    parameters.sort_unstable_by_key(|parameter| parameter.index);
    Ok(parameters)
}

#[cfg(test)]
#[path = "../tests/unit/apc/tests.rs"]
mod tests;
