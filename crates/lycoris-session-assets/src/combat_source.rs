//! Combat source admission belongs to the host preparation boundary. Cached
//! tables/programs contain no source handle; Run and checkpoint restore retain
//! immutable Arcs and mutable combat cursors remain in the engine.

use lycoris_assets::{
    attack_parameters::{AttackPreparationLimits, PreparedAttackParameters},
    combat_ai::{CombatAiLimits, PreparedCombatAi},
    combat_data::{CombatDataLimits, PreparedCombatData},
};
use lycoris_core::{DiskIndex, GameBuild, sha256::Sha256};
use lycoris_engine::combat::assets::BattleSourceTables;
use lycoris_formats::{
    apc::ApcFile,
    bcb::{BcbCounts, BcbFile},
    revision::SourceRevision,
    source::AssetSource,
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    io,
    sync::Arc,
};

type Algorithms = BTreeMap<(u16, u16), Arc<BcbFile>>;

#[derive(Default)]
pub(crate) struct Cache {
    revision: Option<SourceRevision>,
    tables: Option<Arc<BattleSourceTables>>,
    experience_thresholds: Option<Arc<[i32]>>,
    /// Includes characters with no authored algorithm lists: absence is a
    /// prepared native result, so replays do not reread that archive.
    prepared_characters: BTreeSet<u16>,
    algorithms: Algorithms,
    algorithm_counts: BcbCounts,
    algorithm_decoded_bytes: usize,
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

impl Cache {
    fn admit_revision(&self, revision: &SourceRevision, stamp: Option<&str>) -> io::Result<()> {
        if self.revision.as_ref().is_some_and(|old| old != revision)
            || stamp.is_some_and(|stamp| stamp != format!("{revision:?}"))
        {
            return Err(invalid("combat source changed; reopen and prepare again"));
        }
        Ok(())
    }

    fn prepare_tables(
        &mut self,
        source: &dyn AssetSource,
        stamp: Option<&str>,
    ) -> io::Result<Arc<BattleSourceTables>> {
        if let Some(tables) = &self.tables {
            return Ok(tables.clone());
        }
        let proof = ReadProof::new(source);
        let data = PreparedCombatData::load(&proof, CombatDataLimits::default())?;
        self.admit_revision(data.revision(), stamp)?;
        let attacks = PreparedAttackParameters::load(&proof, AttackPreparationLimits::default())?;
        if attacks.revision() != data.revision() {
            return Err(invalid(
                "combat tables and attack archive have different source revisions",
            ));
        }
        let slots = attack_slots(&attacks)?;
        let revision = data.revision().clone();
        let decoded = data.snapshot();
        let resident = ResidentTables::load(&proof)?;
        let (
            fall_coefficients,
            battle_window_descriptors,
            put_effect_descriptors,
            battle_window_native,
        ) = combat_overlay_tables(&proof)?;
        let results_window_native = ResultsOverlay::load(&proof)?;
        let results_skill_names = results_skill_names(&proof)?;
        source.validate_revision(&revision)?;
        let tables = Arc::new(BattleSourceTables {
            source_revision: format!("{revision:?}"),
            content_digest: proof.finish(),
            person_parameters: decoded.person_parameters,
            enemy_parameters: decoded.enemy_parameters,
            item_parameters: decoded.item_parameters,
            experience_growth: decoded.experience_growth,
            item_attacks: decoded.item_attacks,
            tactics: decoded.tactics,
            skill_effects: decoded.skills,
            hero_weapon_thresholds: decoded.thresholds,
            hero_combo_presets: resident.hero_combo_presets,
            permanent_character_orders: resident.permanent_character_orders,
            fall_coefficients,
            battle_window_descriptors,
            put_effect_descriptors,
            battle_window_text: decoded.battle_window_text,
            battle_window_native,
            results_window_native,
            results_skill_names,
            attacks: slots,
        });
        // Publish only after every component has passed decoding, bounds and
        // source revision checks. A failed read never exposes a partial owner.
        self.revision = Some(revision);
        self.experience_thresholds = Some(decoded.experience_thresholds);
        self.tables = Some(tables.clone());
        Ok(tables)
    }

    fn prepare_algorithms(
        &mut self,
        source: &dyn AssetSource,
        stamp: Option<&str>,
        characters: &[u16],
    ) -> io::Result<Algorithms> {
        let requested: BTreeSet<_> = characters.iter().copied().collect();
        let missing: Vec<_> = requested
            .difference(&self.prepared_characters)
            .copied()
            .collect();
        if !missing.is_empty() {
            let mut limits = CombatAiLimits::default();
            if self.prepared_characters.len().saturating_add(missing.len()) > limits.characters {
                return Err(invalid("combat prepared character budget exceeded"));
            }
            limits.scripts = limits
                .scripts
                .checked_sub(self.algorithms.len())
                .ok_or_else(|| invalid("combat prepared algorithm budget exceeded"))?;
            limits.decoded_bytes = limits
                .decoded_bytes
                .checked_sub(self.algorithm_decoded_bytes)
                .ok_or_else(|| invalid("combat prepared algorithm byte budget exceeded"))?;
            limits.bcb = limits.bcb.remaining(self.algorithm_counts)?;
            let prepared = PreparedCombatAi::load(source, &missing, limits)?;
            self.admit_revision(prepared.revision(), stamp)?;
            let counts = self.algorithm_counts.checked_add(prepared.counts())?;
            let bytes = self
                .algorithm_decoded_bytes
                .checked_add(prepared.decoded_bytes())
                .ok_or_else(|| invalid("combat algorithm retained byte count overflow"))?;
            self.revision = Some(prepared.revision().clone());
            self.algorithms.extend(prepared.programs());
            self.prepared_characters.extend(missing);
            self.algorithm_counts = counts;
            self.algorithm_decoded_bytes = bytes;
        }
        Ok(self
            .algorithms
            .iter()
            .filter(|((character, _), _)| requested.contains(character))
            .map(|(&key, value)| (key, value.clone()))
            .collect())
    }

    pub(crate) fn tables_bytes(&self) -> usize {
        self.tables
            .as_ref()
            .map_or(0, |tables| tables.retained_bytes())
            .saturating_add(
                self.experience_thresholds
                    .as_ref()
                    .map_or(0, |table| std::mem::size_of_val(table.as_ref())),
            )
            .saturating_add(self.revision.as_ref().map_or(0, revision_bytes))
    }

    pub(crate) fn algorithms_bytes(&self) -> usize {
        let unique: BTreeMap<_, _> = self
            .algorithms
            .values()
            .map(|program| (Arc::as_ptr(program), program))
            .collect();
        unique
            .values()
            .fold(0usize, |sum, program| {
                sum.saturating_add(program.retained_bytes())
            })
            .saturating_add(
                self.algorithms
                    .len()
                    .saturating_mul(std::mem::size_of::<((u16, u16), Arc<BcbFile>)>()),
            )
            .saturating_add(
                self.prepared_characters
                    .len()
                    .saturating_mul(std::mem::size_of::<u16>()),
            )
    }

    pub(crate) fn algorithm_count(&self) -> usize {
        self.algorithms.len()
    }
    pub(crate) fn character_count(&self) -> usize {
        self.prepared_characters.len()
    }
}

/// Disc29's battle overlay, not the resident overlay or MainELF. Preserve all
/// sixteen native-addressable rows: the final five alias adjacent data.
fn combat_overlay_tables(
    source: &dyn AssetSource,
) -> io::Result<([[u32; 2]; 16], Arc<[u8]>, [[u32; 4]; 7], Arc<[u8]>)> {
    const LIMIT: usize = 16 * 1024 * 1024;
    let size = source.size(DiskIndex(29))?;
    if size > LIMIT as u64 {
        return Err(invalid("combat battle overlay read budget exceeded"));
    }
    let bytes = source.read_range(DiskIndex(29), 0, size)?;
    let decoded;
    let overlay = if matches!(bytes.get(..3), Some(b"SLZ" | b"SLE")) {
        let mut blocks = lycoris_formats::slz::decode_chain(&bytes, LIMIT, 1)?;
        if blocks.len() != 1 {
            return Err(invalid("combat battle overlay is not one block"));
        }
        decoded = blocks.remove(0);
        &decoded
    } else {
        &bytes
    };
    let word = |offset: usize| -> io::Result<u32> {
        Ok(u32::from_le_bytes(
            overlay
                .get(offset..offset + 4)
                .ok_or_else(|| invalid("combat battle overlay truncated"))?
                .try_into()
                .unwrap(),
        ))
    };
    let base = word(8)?;
    if word(0)? != 0 || word(4)? != 4 || base != 0x381180 {
        return Err(invalid(
            "combat battle overlay is not the qualified USA layout",
        ));
    }
    let text_end = 0x40usize
        .checked_add(word(12)? as usize)
        .ok_or_else(|| invalid("combat battle overlay text overflow"))?;
    let data_end = text_end
        .checked_add(word(16)? as usize)
        .ok_or_else(|| invalid("combat battle overlay data overflow"))?;
    if data_end > overlay.len() {
        return Err(invalid("combat battle overlay extent exceeds source"));
    }
    let binding = (0x39dc00 - base) as usize;
    if binding + 16 > text_end
        || [0x3c04003f, 0x3c03003f, 0x24843410, 0x24633414]
            .into_iter()
            .enumerate()
            .any(|(index, expected)| word(binding + index * 4).ok() != Some(expected))
    {
        return Err(invalid("combat Fall table native code identity mismatch"));
    }
    // CBtlEndOtherData is retained in the battle overlay while the Results
    // step2_01 overlay is loaded. Its literal ID selects OtherData4.
    let other_id = (0x3f0f80 - base) as usize;
    if other_id + 8 > text_end || word(other_id)? != 0x03e00008 || word(other_id + 4)? != 0x24020004
    {
        return Err(invalid("Results OtherData native ID binding mismatch"));
    }
    let start = (0x3f3410 - base) as usize;
    if start < text_end || start + 128 > data_end {
        return Err(invalid(
            "combat Fall table lies outside native data segment",
        ));
    }
    let descriptor_start = (0x3f2e08 - base) as usize;
    let descriptor_end = (0x3f2f20 - base) as usize;
    if descriptor_start < text_end || descriptor_end > data_end {
        return Err(invalid(
            "combat window descriptors lie outside native data segment",
        ));
    }
    let battle_window_descriptors = Arc::from(&overlay[descriptor_start..descriptor_end]);
    let window_start = (0x3f2cc0 - base) as usize;
    let window_end = (0x3f3d68 - base) as usize;
    if window_start < text_end || window_end > data_end {
        return Err(invalid(
            "combat window native data lies outside native data segment",
        ));
    }
    let battle_window_native = Arc::from(&overlay[window_start..window_end]);
    let put_effect_start = (0x3f1cb0 - base) as usize;
    if put_effect_start < text_end || put_effect_start + 7 * 16 > data_end {
        return Err(invalid(
            "combat put-effect descriptors lie outside native data segment",
        ));
    }
    Ok((
        std::array::from_fn(|row| {
            std::array::from_fn(|lane| word(start + (row * 2 + lane) * 4).unwrap())
        }),
        battle_window_descriptors,
        std::array::from_fn(|row| {
            std::array::from_fn(|lane| word(put_effect_start + (row * 4 + lane) * 4).unwrap())
        }),
        battle_window_native,
    ))
}

/// Disc31 retains its own header/address space. The Results data is not a
/// slice of disc29's battle windows or disc30's camp overlay at this address.
struct ResultsOverlay;

impl ResultsOverlay {
    fn load(source: &dyn AssetSource) -> io::Result<Arc<[u8]>> {
        const LIMIT: usize = 16 * 1024 * 1024;
        let size = source.size(DiskIndex(31))?;
        if size > LIMIT as u64 {
            return Err(invalid("Results overlay source budget exceeded"));
        }
        let bytes = source.read_range(DiskIndex(31), 0, size)?;
        let overlay = decode_single_block(bytes, LIMIT)?;
        Self::decode(&overlay)
    }

    fn decode(overlay: &[u8]) -> io::Result<Arc<[u8]>> {
        let word = |offset: usize| -> io::Result<u32> {
            Ok(u32::from_le_bytes(
                overlay
                    .get(offset..offset + 4)
                    .ok_or_else(|| invalid("Results overlay truncated"))?
                    .try_into()
                    .unwrap(),
            ))
        };
        let base = word(8)?;
        if word(0)? != 0 || word(4)? != 6 || base != 0x3f5800 {
            return Err(invalid("Results overlay is not the qualified USA step2_01"));
        }
        let text_end = 0x40usize
            .checked_add(word(12)? as usize)
            .ok_or_else(|| invalid("Results overlay text extent overflow"))?;
        let data_end = text_end
            .checked_add(word(16)? as usize)
            .ok_or_else(|| invalid("Results overlay data extent overflow"))?;
        if data_end > overlay.len() {
            return Err(invalid("Results overlay extent exceeds source"));
        }
        // GetSkillNameMsg selects member2 from the manager's embedded
        // CBtlEndOtherData at +2F0. Qualify the actual retail code binding.
        let binding = (0x3f6220 - base) as usize;
        let instructions = [
            0x27bdffe0, 0x24050002, 0xffbf0010, 0x7fb00000, 0x0080802d, 0x8e190304, 0x8f390014,
            0x0320f809, 0x260402f0,
        ];
        if binding + instructions.len() * 4 > text_end
            || instructions
                .into_iter()
                .enumerate()
                .any(|(index, expected)| word(binding + index * 4).ok() != Some(expected))
        {
            return Err(invalid("Results skill-name native code binding mismatch"));
        }
        let start = (0x401480 - base) as usize;
        let end = (0x401680 - base) as usize;
        if start != text_end || end != data_end {
            return Err(invalid(
                "Results native window span is not the qualified data segment",
            ));
        }
        Ok(Arc::from(&overlay[start..end]))
    }
}

fn decode_single_block(bytes: Vec<u8>, limit: usize) -> io::Result<Vec<u8>> {
    if matches!(bytes.get(..3), Some(b"SLZ" | b"SLE")) {
        let mut blocks = lycoris_formats::slz::decode_chain(&bytes, limit, 1)?;
        if blocks.len() != 1 {
            return Err(invalid("Results source is not a single decoded block"));
        }
        Ok(blocks.remove(0))
    } else if bytes.len() <= limit {
        Ok(bytes)
    } else {
        Err(invalid("Results decoded source budget exceeded"))
    }
}

/// Exact OtherData4 member2 admission. The existing OtherData field accessor
/// performs fresh reads, so this boundary retains the decoded member once.
fn results_skill_names(source: &dyn AssetSource) -> io::Result<Arc<[u8]>> {
    use lycoris_formats::kods::Kods;
    const LIMIT: usize = 16 * 1024 * 1024;
    let index_size = source.size(DiskIndex(5))?;
    if index_size > LIMIT as u64 {
        return Err(invalid("Results OtherData index budget exceeded"));
    }
    let index = source.read_range(DiskIndex(5), 0, index_size)?;
    let root = Kods::parse(&index, 0)?;
    let at = root
        .internal_address(25)?
        .ok_or_else(|| invalid("Results OtherData directory is absent"))?;
    let directory = Kods::parse(&index, at)?;
    let span = directory
        .external_span(4, source.size(DiskIndex(206))?)?
        .ok_or_else(|| invalid("Results OtherData4 is absent"))?;
    let length = span.end - span.start;
    if index_size
        .checked_add(length)
        .is_none_or(|size| size > LIMIT as u64)
    {
        return Err(invalid("Results OtherData aggregate read budget exceeded"));
    }
    let bytes = source.read_range(DiskIndex(206), span.start, length)?;
    let group = decode_single_block(bytes, LIMIT)?;
    let table = Kods::parse(&group, 0)?;
    let member = table
        .internal_slices()?
        .into_iter()
        .find(|slice| slice.slot == 2)
        .ok_or_else(|| invalid("Results skill-name member2 is absent"))?;
    let end = member
        .offset
        .checked_add(member.bytes)
        .ok_or_else(|| invalid("Results skill-name member extent overflow"))?;
    let bytes = group
        .get(member.offset..end)
        .ok_or_else(|| invalid("Results skill-name member is truncated"))?
        .to_vec();
    let names = decode_single_block(bytes, LIMIT)?;
    if !names.starts_with(b"RMF1") {
        return Err(invalid(
            "Results skill names are not the native RMF1 container",
        ));
    }
    Ok(Arc::from(names))
}

pub(crate) fn cached_technique_names(
    archive: Option<&lycoris_formats::camp_technique::TechniqueArchive>,
    character: u16,
    style: u8,
    weapon: u8,
) -> io::Result<Option<Arc<[u8]>>> {
    let Some(archive) = archive else {
        return Ok(None);
    };
    archive
        .select(character, style, weapon)
        .map(|data| Some(Arc::from(data.rmf)))
}

fn revision_bytes(revision: &SourceRevision) -> usize {
    match revision {
        SourceRevision::Iso(file) => file.path.capacity(),
        SourceRevision::Folder { root, files } => root
            .capacity()
            .saturating_add(files.capacity().saturating_mul(std::mem::size_of::<(
                DiskIndex,
                lycoris_formats::revision::FileRevision,
            )>()))
            .saturating_add(
                files
                    .iter()
                    .map(|(_, file)| file.path.capacity())
                    .sum::<usize>(),
            ),
    }
}

/// Exact native overlay addressing, including its 64-byte header. Disc2 is
/// resident step0_00; these addresses are not boot-ELF offsets.
struct ResidentTables {
    hero_combo_presets: [[u16; 5]; 4],
    permanent_character_orders: Vec<[u16; 4]>,
}
impl ResidentTables {
    fn load(source: &dyn AssetSource) -> io::Result<Self> {
        const LIMIT: usize = 16 * 1024 * 1024;
        let size = source.size(DiskIndex(2))?;
        if size > LIMIT as u64 {
            return Err(invalid("combat resident overlay read budget exceeded"));
        }
        let bytes = source.read_range(DiskIndex(2), 0, size)?;
        let decoded;
        let overlay = if matches!(bytes.get(..3), Some(b"SLZ" | b"SLE")) {
            let mut blocks = lycoris_formats::slz::decode_chain(&bytes, LIMIT, 1)?;
            if blocks.len() != 1 {
                return Err(invalid("combat resident overlay is not a single block"));
            }
            decoded = blocks.remove(0);
            &decoded
        } else {
            &bytes
        };
        Self::decode(overlay)
    }

    fn decode(overlay: &[u8]) -> io::Result<Self> {
        let word = |offset| -> io::Result<u32> {
            Ok(u32::from_le_bytes(
                overlay
                    .get(offset..offset + 4)
                    .ok_or_else(|| invalid("combat resident overlay header truncated"))?
                    .try_into()
                    .unwrap(),
            ))
        };
        let base = word(8)?;
        if word(0)? != 0 || word(4)? != 1 || base != 0x1a2380 {
            return Err(invalid(
                "combat resident overlay is not the qualified USA layout",
            ));
        }
        let text_end = 0x40usize
            .checked_add(word(12)? as usize)
            .ok_or_else(|| invalid("combat overlay text extent overflow"))?;
        let data_end = text_end
            .checked_add(word(16)? as usize)
            .ok_or_else(|| invalid("combat overlay data extent overflow"))?;
        if data_end > overlay.len() {
            return Err(invalid("combat resident overlay extent exceeds source"));
        }
        let span = |address: u32, length: usize| -> io::Result<&[u8]> {
            let start = address
                .checked_sub(base)
                .ok_or_else(|| invalid("combat resident address below overlay"))?
                as usize;
            let end = start
                .checked_add(length)
                .ok_or_else(|| invalid("combat resident address extent overflow"))?;
            if start < text_end || end > data_end {
                return Err(invalid(
                    "combat resident table lies outside native data segment",
                ));
            }
            Ok(&overlay[start..end])
        };
        // ReleaseEndlessDatas loads stOrder from this exact native binding.
        let binding = (0x2acfe0 - base) as usize;
        if binding + 12 > text_end
            || overlay.get(binding..binding + 12)
                != Some(
                    &[
                        0x37, 0x00, 0x01, 0x3c, 0x2d, 0x40, 0x40, 0x02, 0x30, 0x26, 0x23, 0x94,
                    ][..],
                )
        {
            return Err(invalid("combat resident stOrder code identity mismatch"));
        }
        let combo = span(0x372680, 40)?;
        let hero_combo_presets = std::array::from_fn(|row| {
            std::array::from_fn(|column| {
                let offset = (row * 5 + column) * 2;
                u16::from_le_bytes([combo[offset], combo[offset + 1]])
            })
        });
        let mut permanent_character_orders = Vec::new();
        for index in 0..4096u32 {
            let row = span(0x372630 + index * 8, 8)?;
            let values = std::array::from_fn(|column| {
                u16::from_le_bytes([row[column * 2], row[column * 2 + 1]])
            });
            if values[0] == 0 {
                return Ok(Self {
                    hero_combo_presets,
                    permanent_character_orders,
                });
            }
            permanent_character_orders
                .try_reserve(1)
                .map_err(io::Error::other)?;
            permanent_character_orders.push(values);
        }
        Err(invalid("combat permanent character order budget exceeded"))
    }
}

/// Clone each parsed allocation once while retaining the original disc-183
/// Kods addressing. Alias equality is allocation sharing, not content equality.
fn attack_slots(prepared: &PreparedAttackParameters) -> io::Result<Vec<Option<Arc<ApcFile>>>> {
    let mut members = BTreeMap::<*const ApcFile, Arc<ApcFile>>::new();
    let mut slots = Vec::new();
    slots
        .try_reserve_exact(prepared.slot_count())
        .map_err(io::Error::other)?;
    for slot in 0..prepared.slot_count() {
        slots.push(prepared.member(slot).map(|member| {
            members
                .entry(std::ptr::from_ref(member))
                .or_insert_with(|| Arc::new(member.clone()))
                .clone()
        }));
    }
    Ok(slots)
}

/// Provenance hashes the exact successful source reads with their native
/// addresses. It includes APC source bytes, holes and aliases in the original
/// Kods table, avoiding a reconstruction from parsed floats or invented IDs.
struct ReadProof<'a> {
    source: &'a dyn AssetSource,
    hash: RefCell<Sha256>,
}

impl<'a> ReadProof<'a> {
    fn new(source: &'a dyn AssetSource) -> Self {
        let mut hash = Sha256::new();
        hash.update(b"lycoris-usa-combat-source-v1\0");
        Self {
            source,
            hash: RefCell::new(hash),
        }
    }
    fn finish(self) -> [u8; 32] {
        self.hash.into_inner().finish()
    }
}

impl AssetSource for ReadProof<'_> {
    fn revision(&self) -> io::Result<SourceRevision> {
        self.source.revision()
    }
    fn validate_revision(&self, revision: &SourceRevision) -> io::Result<()> {
        self.source.validate_revision(revision)
    }
    fn indices(&self) -> Vec<DiskIndex> {
        self.source.indices()
    }
    fn size(&self, disk: DiskIndex) -> io::Result<u64> {
        self.source.size(disk)
    }
    fn read_range(&self, disk: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        let bytes = self.source.read_range(disk, offset, length)?;
        if bytes.len() as u64 != length {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "combat provenance source short read",
            ));
        }
        let mut hash = self.hash.borrow_mut();
        hash.update(&disk.0.to_le_bytes());
        hash.update(&offset.to_le_bytes());
        hash.update(&length.to_le_bytes());
        hash.update(&bytes);
        Ok(bytes)
    }
}

impl crate::SourceAssets {
    fn require_combat_source_build(&self) -> io::Result<()> {
        if self.build == GameBuild::Usa {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "combat source preparation requires the qualified USA build",
            ))
        }
    }

    pub(crate) fn prepare_combat_tables(&mut self) -> io::Result<Arc<BattleSourceTables>> {
        self.require_combat_source_build()?;
        let revision = self.source.revision()?;
        self.combat_source
            .admit_revision(&revision, self.source_revision.as_deref())?;
        let technique_archive = if self.technique_archive.is_none() {
            Some(lycoris_formats::camp_technique::TechniqueArchive::load(
                self.source.as_ref(),
            )?)
        } else {
            None
        };
        let tables = self
            .combat_source
            .prepare_tables(self.source.as_ref(), self.source_revision.as_deref())?;
        self.source.validate_revision(&revision)?;
        if let Some(archive) = technique_archive {
            self.technique_archive = Some(archive);
        }
        // Existing field/script accessors now share the admitted immutable
        // bytes and experience thresholds instead of issuing later reads.
        self.item_parameters = Some(Some(tables.item_parameters.clone()));
        self.experience_growth = Some(tables.experience_growth.clone());
        self.party_experience_thresholds = Some(self.combat_source.experience_thresholds.clone());
        Ok(tables)
    }

    pub(crate) fn prepare_combat_algorithms(
        &mut self,
        characters: &[u16],
    ) -> io::Result<Algorithms> {
        self.require_combat_source_build()?;
        self.combat_source.prepare_algorithms(
            self.source.as_ref(),
            self.source_revision.as_deref(),
            characters,
        )
    }

    /// Prepare the exact modeling selectors requested by the battle loader.
    /// Call this at the host preparation boundary before entering Run. The
    /// selectors are authored model choices, not character instances or an
    /// inferred default, and the normal selected RCAD/LookFacts/model caches
    /// become the sole source of the later actor-loader readiness checks.
    pub fn prepare_battle_character_models(&mut self, models: &[(u16, u8)]) -> io::Result<()> {
        self.require_combat_source_build()?;
        let selected: BTreeSet<_> = models.iter().copied().collect();
        if selected.len() > 4096 {
            return Err(invalid("combat selected-model preparation budget exceeded"));
        }
        if selected.is_empty() {
            return Ok(());
        }
        let revision = self.source.revision()?;
        self.combat_source
            .admit_revision(&revision, self.source_revision.as_deref())?;
        for (character, selector) in selected {
            let file = lycoris_engine::placement::character_file(u32::from(character), self.build)
                .ok_or_else(|| {
                    invalid(format!("combat character {character} has no native file"))
                })?;
            if lycoris_engine::world::EventAssets::model_read_complete(self, file.disk, selector)?
                != Some(true)
            {
                return Err(invalid(format!(
                    "combat character {character} model {selector} has no prepared model chain"
                )));
            }
        }
        self.source.validate_revision(&revision)?;
        self.combat_source.revision = Some(revision);
        Ok(())
    }

    /// Pure inspection of an admitted snapshot; this never prepares or reads.
    pub fn cached_battle_tables(&self) -> Option<Arc<BattleSourceTables>> {
        self.combat_source.tables.clone()
    }
}

#[cfg(test)]
#[path = "../tests/unit/combat_source.rs"]
mod tests;
