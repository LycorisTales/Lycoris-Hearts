//! Combat source admission belongs to the host preparation boundary. Cached
//! tables/programs contain no source handle; Run and checkpoint restore retain
//! immutable Arcs and mutable combat cursors remain in the engine.

use crate::embedded;
use lycoris_assets::{
    attack_parameters::{AttackPreparationLimits, PreparedAttackParameters},
    combat_ai::{CombatAiLimits, PreparedCombatAi},
    combat_data::{CombatDataLimits, PreparedCombatData},
};
use lycoris_core::{DiskIndex, GameBuild, digest::Digest};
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
        build: GameBuild,
        stamp: Option<&str>,
    ) -> io::Result<Arc<BattleSourceTables>> {
        if let Some(tables) = &self.tables {
            return Ok(tables.clone());
        }
        let proof = ReadProof::new(source);
        let data = PreparedCombatData::load(&proof, build, CombatDataLimits::default())?;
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
        let results_skill_names = results_skill_names(&proof)?;
        source.validate_revision(&revision)?;
        let window = embedded::battle_window_native(build);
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
            // The resident, battle-overlay and Results tables are built in.
            hero_combo_presets: embedded::HERO_COMBO_PRESETS,
            permanent_character_orders: embedded::PERMANENT_CHARACTER_ORDERS.to_vec(),
            fall_coefficients: embedded::FALL_TABLE,
            battle_window_descriptors: Arc::from(&window[embedded::BATTLE_WINDOW_DESCRIPTORS]),
            put_effect_descriptors: embedded::PUT_EFFECT_DESCRIPTORS,
            battle_window_text: decoded.battle_window_text,
            battle_window_native: Arc::from(&window[..]),
            results_window_native: Arc::from(&embedded::RESULTS_WINDOW_NATIVE[..]),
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

/// `Ok(None)`: the archive is not admitted yet (a host condition). An empty
/// technique slot (`select_slot` answers `None`: CCampTecOtherData::GetData
/// USA31B9B0 answers 0, or no record matches in SetupTecData 31BDC8..31BEAC)
/// comes back as the error `camp_technique::is_empty_slot` recognises, so
/// the results page can carry on without the name (GetTecMsg USA3F0440).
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
        SourceRevision::Modded { base, mods } => {
            revision_bytes(base).saturating_add(std::mem::size_of_val(mods))
        }
    }
}

/// Exact native overlay addressing, including its 64-byte header. Disc2 is
/// resident step0_00; these addresses are not boot-ELF offsets.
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
    hash: RefCell<Digest>,
}

impl<'a> ReadProof<'a> {
    fn new(source: &'a dyn AssetSource) -> Self {
        let mut hash = Digest::new();
        hash.update(b"lycoris-usa-combat-source-v2\0");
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
    pub(crate) fn prepare_combat_tables(&mut self) -> io::Result<Arc<BattleSourceTables>> {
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
        let tables = self.combat_source.prepare_tables(
            self.source.as_ref(),
            self.build,
            self.source_revision.as_deref(),
        )?;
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
