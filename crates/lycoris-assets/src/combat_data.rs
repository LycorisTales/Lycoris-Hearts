//! Source-prepared USA battle tables. Live persons still come from PersonalStore;
//! this snapshot preserves native defaults and immutable enemy/item/reward data.
use lycoris_core::{DiskIndex, GameBuild};
use lycoris_formats::{
    apc::ApcLimits,
    battle_sets::{BattleSetFile, BattleSetKind},
    datacenter::parameter_file,
    item_parameters::ItemParameters,
    kods::Kods,
    reader::Reader,
    revision::SourceRevision,
    save::{PERSONAL_COUNT, PERSONAL_STRIDE},
    slz,
    source::AssetSource,
};
use std::{cell::Cell, io, sync::Arc};

pub(crate) fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// Every preparation read, including DataCenter's index read, shares this cap.
pub(crate) struct SourceBudget<'a> {
    source: &'a dyn AssetSource,
    limit: usize,
    read: Cell<usize>,
}

impl<'a> SourceBudget<'a> {
    pub(crate) fn new(source: &'a dyn AssetSource, limit: usize) -> Self {
        Self {
            source,
            limit,
            read: Cell::new(0),
        }
    }
    pub(crate) fn bytes_read(&self) -> usize {
        self.read.get()
    }
    pub(crate) fn whole(&self, disk: DiskIndex) -> io::Result<Vec<u8>> {
        self.read_range(disk, 0, self.size(disk)?)
    }
}

impl AssetSource for SourceBudget<'_> {
    fn revision(&self) -> io::Result<SourceRevision> {
        self.source.revision()
    }
    fn validate_revision(&self, expected: &SourceRevision) -> io::Result<()> {
        self.source.validate_revision(expected)
    }
    fn indices(&self) -> Vec<DiskIndex> {
        self.source.indices()
    }
    fn size(&self, disk: DiskIndex) -> io::Result<u64> {
        self.source.size(disk)
    }
    fn read_range(&self, disk: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        let size = self.source.size(disk)?;
        if offset.checked_add(length).is_none_or(|end| end > size) {
            return Err(invalid("combat source read exceeds file extent"));
        }
        let bytes =
            usize::try_from(length).map_err(|_| invalid("combat source read length overflow"))?;
        let next = self
            .read
            .get()
            .checked_add(bytes)
            .filter(|next| *next <= self.limit)
            .ok_or_else(|| invalid("combat aggregate source read budget exceeded"))?;
        self.read.set(next);
        let result = self.source.read_range(disk, offset, length)?;
        if result.len() as u64 != length {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "combat source short read",
            ));
        }
        Ok(result)
    }
}

pub(crate) fn decode_block_zero(bytes: &[u8], limit: usize) -> io::Result<Vec<u8>> {
    if bytes.starts_with(b"SLZ") {
        let header = slz::Header::parse(bytes)?;
        let encoded = usize::try_from(header.compressed_size)
            .map_err(|_| invalid("combat compressed extent overflow"))?;
        let decoded = usize::try_from(header.raw_size)
            .map_err(|_| invalid("combat decoded extent overflow"))?;
        let end = 16usize
            .checked_add(encoded)
            .ok_or_else(|| invalid("combat compressed extent overflow"))?;
        let payload = bytes
            .get(16..end)
            .ok_or_else(|| invalid("combat compressed payload truncated"))?;
        return slz::decode_payload(payload, header.mode, decoded, limit);
    }
    if bytes.len() > limit {
        return Err(invalid("combat aggregate decoded byte budget exceeded"));
    }
    let mut result = Vec::new();
    result
        .try_reserve_exact(bytes.len())
        .map_err(io::Error::other)?;
    result.extend_from_slice(bytes);
    Ok(result)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CombatDataLimits {
    pub read_bytes: usize,
    pub decoded_bytes: usize,
    pub person_records: usize,
    pub enemy_records: usize,
    pub item_records: usize,
    pub skill_rows: usize,
    pub attack_sets: ApcLimits,
}

impl Default for CombatDataLimits {
    fn default() -> Self {
        Self {
            read_bytes: 32 * 1024 * 1024,
            decoded_bytes: 16 * 1024 * 1024,
            person_records: PERSONAL_COUNT,
            enemy_records: 4096,
            item_records: 4096,
            skill_rows: 4096,
            attack_sets: ApcLimits::default(),
        }
    }
}

/// These Arc fields can be copied into engine-owned snapshots without exposing
/// source access or introducing an engine dependency on the asset crate.
#[derive(Debug, Clone)]
pub struct CombatDataDecoded {
    pub person_parameters: Arc<[u8]>,
    pub enemy_parameters: Arc<[u8]>,
    pub item_parameters: Arc<[u8]>,
    pub experience_growth: Arc<[u8]>,
    pub item_attacks: Arc<[u8]>,
    pub tactics: Arc<[u8]>,
    pub battle_window_text: std::collections::BTreeMap<u16, Arc<[u8]>>,
    pub skills: Arc<[[u32; 6]]>,
    pub thresholds: [[u16; 11]; 4],
    pub experience_thresholds: Arc<[i32]>,
}

pub struct PreparedCombatData {
    revision: SourceRevision,
    data: CombatDataDecoded,
    item_limit: usize,
    read_bytes: usize,
    decoded_bytes: usize,
    table_bytes: usize,
}

/// One native enemy record in the common (sixteen-word name) layout.
const ENEMY_STRIDE: usize = 0x6C;
/// Japanese person and enemy records hold eight name words at +0x2C, not
/// sixteen; every later field sits this many bytes earlier.
const JAPANESE_NAME_SHORTFALL: usize = 16;
const NAME_END_JAPAN: usize = 0x3C;

/// Widen Japanese records to the common layout, exactly as
/// `PersonalData::from_native_bytes` widens a saved person: the name's unused
/// second half is zero and every later field moves sixteen bytes.
fn widen_japanese_names(bytes: &[u8], native_stride: usize) -> io::Result<Vec<u8>> {
    if bytes.is_empty() || bytes.len() % native_stride != 0 {
        return Err(invalid("Japanese battle record table has a partial record"));
    }
    let records = bytes.len() / native_stride;
    let mut wide = Vec::new();
    wide.try_reserve_exact(records * (native_stride + JAPANESE_NAME_SHORTFALL))
        .map_err(io::Error::other)?;
    for record in bytes.chunks_exact(native_stride) {
        wide.extend_from_slice(&record[..NAME_END_JAPAN]);
        wide.extend_from_slice(&[0; JAPANESE_NAME_SHORTFALL]);
        wide.extend_from_slice(&record[NAME_END_JAPAN..]);
    }
    Ok(wide)
}

impl PreparedCombatData {
    /// `build` selects the native person/enemy record layout; Japanese records
    /// are widened to the common layout the engine reads.
    pub fn load(
        source: &dyn AssetSource,
        build: GameBuild,
        limits: CombatDataLimits,
    ) -> io::Result<Self> {
        let revision = source.revision()?;
        let budget = SourceBudget::new(source, limits.read_bytes);
        let mut output = 0usize;
        let mut decode = |bytes: &[u8]| -> io::Result<Vec<u8>> {
            let remaining = limits
                .decoded_bytes
                .checked_sub(output)
                .ok_or_else(|| invalid("combat aggregate decoded byte budget exceeded"))?;
            let data = decode_block_zero(bytes, remaining)?;
            output = output
                .checked_add(data.len())
                .ok_or_else(|| invalid("combat decoded extent overflow"))?;
            Ok(data)
        };
        let mut parameter = |kind| -> io::Result<Vec<u8>> {
            let disk =
                parameter_file(kind).ok_or_else(|| invalid("invalid battle parameter kind"))?;
            decode(&budget.whole(disk)?)
        };
        let mut persons = parameter(0)?;
        let mut enemies = parameter(1)?;
        if build == GameBuild::Japan {
            persons = widen_japanese_names(&persons, PERSONAL_STRIDE - JAPANESE_NAME_SHORTFALL)?;
            enemies = widen_japanese_names(&enemies, ENEMY_STRIDE - JAPANESE_NAME_SHORTFALL)?;
        }
        let items = parameter(5)?;
        let index = budget.whole(DiskIndex(5))?;
        let root = Kods::parse(&index, 0)?;
        let directory_at = root
            .internal_address(25)?
            .ok_or_else(|| invalid("missing battle OtherData directory"))?;
        let directory = Kods::parse(&index, directory_at)?;
        let data_size = budget.size(DiskIndex(206))?;
        let region = |id| -> io::Result<Vec<u8>> {
            let span = directory
                .external_span(id, data_size)?
                .ok_or_else(|| invalid(format!("missing battle OtherData {id}")))?;
            budget.read_range(DiskIndex(206), span.start, span.end - span.start)
        };
        let other2 = decode(&region(2)?)?;
        let tactics = decode(member(&other2, 1)?)?;
        let mut battle_window_text = std::collections::BTreeMap::new();
        for id in [2u16, 5, 6, 7] {
            battle_window_text.insert(id, Arc::from(decode(member(&other2, usize::from(id))?)?));
        }
        let item_attacks = decode(member(&other2, 3)?)?;
        let threshold_bytes = decode(member(&other2, 4)?)?;
        let thresholds = parse_thresholds(&threshold_bytes)?;
        let other5 = decode(&region(5)?)?;
        let experience_bytes = decode(member(&other5, 1)?)?;
        if experience_bytes.len() != 3 * 99 * 4 {
            return Err(invalid(
                "battle experience thresholds are not a 3-by-99 i32 table",
            ));
        }
        let mut experience_thresholds = Vec::new();
        experience_thresholds
            .try_reserve_exact(3 * 99)
            .map_err(io::Error::other)?;
        for bytes in experience_bytes.chunks_exact(4) {
            experience_thresholds
                .push(i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]));
        }
        let skill_bytes = decode(member(&other5, 2)?)?;
        if skill_bytes.len() % 24 != 0 {
            return Err(invalid("battle skill table has a partial record"));
        }
        let rows = skill_bytes.len() / 24;
        if rows > limits.skill_rows {
            return Err(invalid("battle skill row budget exceeded"));
        }
        let mut skills = Vec::new();
        skills.try_reserve_exact(rows).map_err(io::Error::other)?;
        for row in skill_bytes.chunks_exact(24) {
            skills.push(std::array::from_fn(|index| {
                let at = index * 4;
                u32::from_le_bytes([row[at], row[at + 1], row[at + 2], row[at + 3]])
            }));
        }
        let growth = decode(&region(6)?)?;
        let decoded_bytes = output;
        let data = CombatDataDecoded {
            person_parameters: Arc::from(persons),
            enemy_parameters: Arc::from(enemies),
            item_parameters: Arc::from(items),
            experience_growth: Arc::from(growth),
            item_attacks: Arc::from(item_attacks),
            tactics: Arc::from(tactics),
            battle_window_text,
            skills: Arc::from(skills),
            thresholds,
            experience_thresholds: Arc::from(experience_thresholds),
        };
        let mut prepared = Self::from_decoded(revision, data, limits)?;
        source.validate_revision(prepared.revision())?;
        prepared.read_bytes = budget.bytes_read();
        prepared.decoded_bytes = decoded_bytes;
        Ok(prepared)
    }

    pub fn from_decoded(
        revision: SourceRevision,
        data: CombatDataDecoded,
        limits: CombatDataLimits,
    ) -> io::Result<Self> {
        let decoded_bytes = [
            data.person_parameters.len(),
            data.enemy_parameters.len(),
            data.item_parameters.len(),
            data.experience_growth.len(),
            data.item_attacks.len(),
            data.tactics.len(),
            data.battle_window_text
                .values()
                .map(|bytes| bytes.len())
                .sum::<usize>(),
            data.skills.len().saturating_mul(24),
            data.experience_thresholds.len().saturating_mul(4),
            4 * 11 * 2,
        ]
        .into_iter()
        .try_fold(0usize, |total, bytes| {
            total
                .checked_add(bytes)
                .ok_or_else(|| invalid("battle table byte count overflow"))
        })?;
        if decoded_bytes > limits.decoded_bytes {
            return Err(invalid("combat aggregate decoded byte budget exceeded"));
        }
        let persons = data.person_parameters.len() / PERSONAL_STRIDE;
        if persons == 0
            || persons > limits.person_records
            || data.person_parameters.len() % PERSONAL_STRIDE != 0
        {
            return Err(invalid("invalid battle person table extent or budget"));
        }
        let enemies = data.enemy_parameters.len() / ENEMY_STRIDE;
        if enemies == 0
            || enemies > limits.enemy_records
            || data.enemy_parameters.len() % ENEMY_STRIDE != 0
        {
            return Err(invalid("invalid battle enemy table extent or budget"));
        }
        ItemParameters::parse(&data.item_parameters, limits.item_records)?;
        if data.skills.len() > limits.skill_rows {
            return Err(invalid("battle skill row budget exceeded"));
        }
        if data.experience_thresholds.len() != 3 * 99 {
            return Err(invalid("battle experience threshold count is invalid"));
        }
        let growth_bytes = persons
            .checked_mul(99)
            .and_then(|rows| rows.checked_mul(5))
            .ok_or_else(|| invalid("battle growth extent overflow"))?;
        if data.experience_growth.len() < growth_bytes {
            return Err(invalid("battle growth table is truncated"));
        }
        let item_sets =
            BattleSetFile::parse(&data.item_attacks, BattleSetKind::Item, limits.attack_sets)?;
        BattleSetFile::parse(
            &data.tactics,
            BattleSetKind::Tactics,
            limits.attack_sets.remaining(item_sets.counts())?,
        )?;
        Ok(Self {
            revision,
            data,
            item_limit: limits.item_records,
            read_bytes: 0,
            decoded_bytes,
            table_bytes: decoded_bytes,
        })
    }

    pub fn revision(&self) -> &SourceRevision {
        &self.revision
    }
    pub fn read_bytes(&self) -> usize {
        self.read_bytes
    }
    pub fn decoded_bytes(&self) -> usize {
        self.decoded_bytes
    }
    pub fn snapshot(&self) -> CombatDataDecoded {
        self.data.clone()
    }
    /// Referenced table contents, including the fixed threshold array and excluding
    /// container/allocator bookkeeping. Shared Arcs are counted per field.
    pub fn retained_bytes(&self) -> usize {
        self.table_bytes
    }
    pub fn person_parameters(&self) -> Arc<[u8]> {
        self.data.person_parameters.clone()
    }
    pub fn enemy_parameters(&self) -> Arc<[u8]> {
        self.data.enemy_parameters.clone()
    }
    pub fn item_parameters(&self) -> Arc<[u8]> {
        self.data.item_parameters.clone()
    }
    pub fn experience_growth(&self) -> Arc<[u8]> {
        self.data.experience_growth.clone()
    }
    pub fn item_attacks(&self) -> Arc<[u8]> {
        self.data.item_attacks.clone()
    }
    pub fn tactics(&self) -> Arc<[u8]> {
        self.data.tactics.clone()
    }
    pub fn skills(&self) -> Arc<[[u32; 6]]> {
        self.data.skills.clone()
    }
    pub fn thresholds(&self) -> [[u16; 11]; 4] {
        self.data.thresholds
    }
    pub fn experience_thresholds(&self) -> Arc<[i32]> {
        self.data.experience_thresholds.clone()
    }
    pub fn hero_weapon_thresholds(&self) -> &[[u16; 11]; 4] {
        &self.data.thresholds
    }
    pub fn skill_effects(&self) -> &[[u32; 6]] {
        &self.data.skills
    }
    pub fn item_table(&self) -> io::Result<ItemParameters<'_>> {
        ItemParameters::parse(&self.data.item_parameters, self.item_limit)
    }

    pub fn person_record(&self, id: u16) -> Option<&[u8; PERSONAL_STRIDE]> {
        let at = usize::from(id).checked_mul(PERSONAL_STRIDE)?;
        self.data
            .person_parameters
            .get(at..at.checked_add(PERSONAL_STRIDE)?)?
            .try_into()
            .ok()
    }

    pub fn enemy_record(&self, id: u16, variant: u8) -> Option<CombatEnemyRecord<'_>> {
        let variant = variant & 0x1F;
        let start = usize::from(id.checked_sub(1000)?).checked_mul(ENEMY_STRIDE)?;
        let scan = |wanted| {
            self.data
                .enemy_parameters
                .get(start..)?
                .chunks_exact(ENEMY_STRIDE)
                .map(|bytes| CombatEnemyRecord { bytes })
                .take_while(|record| record.character() != 0)
                .find(|record| record.character() == id && record.variant() == wanted)
        };
        scan(variant).or_else(|| scan(0))
    }

    pub fn growth(&self, character: u16, level: u8) -> Option<[u8; 5]> {
        if !(1..=99).contains(&level)
            || usize::from(character) >= self.data.person_parameters.len() / PERSONAL_STRIDE
        {
            return None;
        }
        let at = usize::from(character)
            .checked_mul(99)?
            .checked_add(usize::from(level) - 1)?
            .checked_mul(5)?;
        self.data
            .experience_growth
            .get(at..at.checked_add(5)?)?
            .try_into()
            .ok()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnemyDrop {
    pub item: u16,
    pub count: u8,
    pub flags: u8,
}

#[derive(Debug, Clone, Copy)]
pub struct CombatEnemyRecord<'a> {
    bytes: &'a [u8],
}

impl<'a> CombatEnemyRecord<'a> {
    pub fn bytes(&self) -> &'a [u8] {
        self.bytes
    }
    pub fn life_prefix(&self) -> &'a [u8] {
        &self.bytes[..0x54]
    }
    pub fn character(&self) -> u16 {
        u16::from_le_bytes([self.bytes[0x26], self.bytes[0x27]])
    }
    pub fn variant(&self) -> u8 {
        (self.bytes[0x10] >> 5) | ((self.bytes[0x11] & 1) << 3)
    }
    pub fn money(&self) -> u16 {
        u16::from_le_bytes([self.bytes[0x28], self.bytes[0x29]])
    }
    pub fn experience(&self) -> u16 {
        u16::from_le_bytes([self.bytes[0x2A], self.bytes[0x2B]])
    }
    pub fn normal_drop_rate(&self) -> u8 {
        self.bytes[0x68]
    }
    pub fn drops(&self) -> [EnemyDrop; 5] {
        std::array::from_fn(|slot| {
            let at = 0x54 + slot * 4;
            EnemyDrop {
                item: u16::from_le_bytes([self.bytes[at], self.bytes[at + 1]]),
                count: self.bytes[at + 2],
                flags: self.bytes[at + 3],
            }
        })
    }
}

fn member(bytes: &[u8], member: usize) -> io::Result<&[u8]> {
    let table = Kods::parse(bytes, 0)?;
    let slice = table
        .internal_slices()?
        .into_iter()
        .find(|slice| slice.slot == member)
        .ok_or_else(|| invalid(format!("missing battle OtherData member {member}")))?;
    let end = slice
        .offset
        .checked_add(slice.bytes)
        .ok_or_else(|| invalid("battle OtherData member extent overflow"))?;
    bytes
        .get(slice.offset..end)
        .ok_or_else(|| invalid("battle OtherData member exceeds region"))
}

fn parse_thresholds(bytes: &[u8]) -> io::Result<[[u16; 11]; 4]> {
    let reader = Reader::new(bytes);
    reader
        .bytes(0, 96)
        .map_err(|_| invalid("battle weapon thresholds are truncated"))?;
    if &bytes[..4] != b"0DTH"
        || reader.u32(4).map_err(|error| invalid(error.to_string()))? != 0x0001_0001
    {
        return Err(invalid("invalid battle weapon threshold header"));
    }
    Ok(std::array::from_fn(|class| {
        std::array::from_fn(|index| {
            let at = 8 + 22 * class + 2 * index;
            u16::from_le_bytes([bytes[at], bytes[at + 1]])
        })
    }))
}

#[cfg(test)]
#[path = "../tests/unit/combat_data/tests.rs"]
mod tests;
