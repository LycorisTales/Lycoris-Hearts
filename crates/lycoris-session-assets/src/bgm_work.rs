//! Immutable, revision-bracketed preparation for the native BGM service.
//!
//! Source I/O and catalog/table validation happen here, outside Run. The BGM
//! catalog and room table are built into the code (boot ELF 0x146740 and
//! 0x146960), and the catalog binding/setter/Init code the port implements
//! (0x124c08, 0x1312b0, 0x131308) is a constant identity. USA and Japan share
//! all of these bytes, so neither the boot executable nor its product code is
//! read: a modified disc keeps working. The engine service owns the mutable
//! work chain; this cache contains no decoder history.
use lycoris_core::{DiskIndex, GameBuild};
use lycoris_engine::{
    bgm_control::QualifiedBgmInit,
    bgm_service::{BgmService, BgmServicePort},
    bgm_source::{
        BGM_BINDING_SHA256, BGM_NATIVE_INIT_SHA256, BgmCatalogEntryIdentity, BgmPreparedAdmission,
        BgmSourceDescriptor,
    },
};
use lycoris_formats::{sac::work, source::AssetSource};
use std::{collections::BTreeMap, io, sync::Arc};

/// Boot ELF address of the embedded catalog; recorded in each descriptor.
const CATALOG_ADDRESS: u32 = 0x146740;
const CATALOG_ENTRIES: usize = crate::embedded::BGM_CATALOG.len() / 4;
const CATALOG: &[u8] = &crate::embedded::BGM_CATALOG;

pub(crate) struct BgmSourceFactory {
    build: GameBuild,
    tables: Option<work::QualifiedTables>,
    cache: BTreeMap<u32, BgmPreparedAdmission>,
}
impl BgmSourceFactory {
    /// The BGM service (and the native SE service it owns) for a retail
    /// release, USA or Japan, including modified discs of either.
    pub(crate) fn for_game(build: GameBuild) -> Option<Self> {
        matches!(build, GameBuild::Usa | GameBuild::Japan).then(|| Self {
            build,
            tables: None,
            cache: BTreeMap::new(),
        })
    }
    fn qualify(&mut self) -> io::Result<&work::QualifiedTables> {
        if self.tables.is_none() {
            // Every selected kind and disk comes from the checked source row;
            // the numeric music->disk relation is not the source authority.
            for row in CATALOG.as_chunks::<4>().0 {
                if row[0] != 0 || row[1] != 0 || u16::from_le_bytes([row[2], row[3]]) == 0 {
                    return Err(invalid(
                        "BGM catalog contains an unqualified kind/reserved/disk row",
                    ));
                }
            }
            self.tables = Some(work::QualifiedTables::builtin()?);
        }
        Ok(self.tables.as_ref().unwrap())
    }
    pub(crate) fn service(
        &mut self,
        _source: &dyn AssetSource,
        _secondary: bool,
    ) -> io::Result<Option<Arc<dyn BgmServicePort>>> {
        self.qualify()?;
        Ok(Some(Arc::new(BgmService::new(
            QualifiedBgmInit::usa_small_ring(false),
        )?)))
    }
    pub(crate) fn service_with_sound(
        &mut self,
        source: &dyn AssetSource,
        secondary: bool,
    ) -> io::Result<Option<Arc<dyn BgmServicePort>>> {
        self.qualify()?;
        let sound = super::native_sound_source::cold_work(
            source,
            &crate::embedded::BGM_ROOM_TABLE,
            secondary,
        )?;
        Ok(Some(Arc::new(BgmService::new_with_sound(
            QualifiedBgmInit::usa_small_ring(false),
            sound,
        )?)))
    }
    pub(crate) fn prepare(
        &mut self,
        source: &dyn AssetSource,
        music: u32,
        expected_revision: Option<&str>,
    ) -> io::Result<Option<BgmPreparedAdmission>> {
        if music == 0 || music as usize > CATALOG_ENTRIES {
            return Ok(None);
        }
        self.qualify()?;
        let revision = source.revision()?;
        if expected_revision.is_some_and(|expected| expected != format!("{revision:?}")) {
            return Err(invalid(
                "BGM source changed before preparation; reopen the session",
            ));
        }
        if let Some(admission) = self.cache.get(&music).cloned() {
            source.validate_revision(&revision)?;
            return Ok(Some(admission));
        }
        let tables = self.tables.as_ref().unwrap();
        let ordinal = music as usize - 1;
        let row = &CATALOG[ordinal * 4..ordinal * 4 + 4];
        let disk = u32::from(u16::from_le_bytes([row[2], row[3]]));
        let bytes = source.size(DiskIndex(disk))?;
        if bytes == 0 || bytes as usize > work::SOURCE_LIMIT {
            return Err(invalid("BGM SAC body is empty or exceeds 128 MiB"));
        }
        let input: Arc<[u8]> = source.read_range(DiskIndex(disk), 0, bytes)?.into();
        if input.len() as u64 != bytes {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "BGM source read was short",
            ));
        }
        let prepared = Arc::new(work::PreparedSource::prepare(input, tables)?);
        let descriptor = Arc::new(BgmSourceDescriptor {
            music,
            build: self.build,
            catalog: BgmCatalogEntryIdentity {
                build: self.build,
                table_address: CATALOG_ADDRESS,
                table_bytes: CATALOG.len() as u32,
                table_sha256: work::hash(CATALOG),
                ordinal: ordinal as u32,
                entry_sha256: work::hash(row),
                binding_sha256: BGM_BINDING_SHA256,
                native_init_sha256: BGM_NATIVE_INIT_SHA256,
                kind: row[0],
                disk,
                start_offset: 0,
            },
            disk,
            offset: 0,
            bytes,
            identity: prepared.identity.clone(),
            source_revision: Some(format!("{revision:?}")),
        });
        let admission = BgmPreparedAdmission {
            descriptor,
            work: prepared,
        };
        admission.validate()?;
        source.validate_revision(&revision)?;
        if admission.work.retained_bytes() > work::SOURCE_LIMIT {
            return Err(invalid(
                "BGM immutable source/index retention exceeds 128 MiB",
            ));
        }
        while self.cache.len() >= 3
            || self
                .cache
                .values()
                .map(|entry| entry.work.retained_bytes())
                .sum::<usize>()
                + admission.work.retained_bytes()
                > work::SOURCE_LIMIT
        {
            let Some(key) = self.cache.keys().next().copied() else {
                break;
            };
            self.cache.remove(&key);
        }
        self.cache.insert(music, admission.clone());
        Ok(Some(admission))
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[cfg(test)]
#[path = "../tests/unit/bgm_work/tests.rs"]
mod tests;
