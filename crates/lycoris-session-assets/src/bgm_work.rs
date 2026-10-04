//! Immutable, revision-bracketed preparation for the native BGM service.
//!
//! Source I/O and catalog/table validation happen here, outside Run. The engine
//! service owns the mutable work chain; this cache contains no decoder history.
use lycoris_core::{DiskIndex, GameBuild, sha256::Sha256};
use lycoris_engine::{
    bgm_control::QualifiedBgmInit,
    bgm_service::{BgmService, BgmServicePort},
    bgm_source::{BgmCatalogEntryIdentity, BgmPreparedAdmission, BgmSourceDescriptor},
};
use lycoris_formats::{
    build, iso::IsoSource, revision::FileRevision, sac::work, source::AssetSource,
};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::Arc,
};

const BOOT_LIMIT: u64 = 16 * 1024 * 1024;
const CATALOG_ADDRESS: u32 = 0x146740;
const CATALOG_ENTRIES: usize = 134;
const CATALOG_HASH: &str = "165dbc25dfb94348516dd58eda41513c293f71ad09b19b9a55ff708259e256fe";

struct Qualified {
    catalog: Arc<[u8]>,
    tables: work::QualifiedTables,
    boot_revision: FileRevision,
    binding_hash: [u8; 32],
    native_init_hash: [u8; 32],
    room_table: Arc<[u8]>,
}
pub(crate) struct BgmSourceFactory {
    path: PathBuf,
    qualified: Option<Qualified>,
    attempted: bool,
    cache: BTreeMap<u32, BgmPreparedAdmission>,
}
impl BgmSourceFactory {
    pub(crate) fn for_game(path: &Path, build: GameBuild) -> Option<Self> {
        (build == GameBuild::Usa).then(|| Self {
            path: path.to_owned(),
            qualified: None,
            attempted: false,
            cache: BTreeMap::new(),
        })
    }
    fn qualify(&mut self) -> io::Result<Option<&Qualified>> {
        if !self.attempted {
            let Some((boot, revision)) = read_boot(&self.path)? else {
                self.attempted = true;
                return Ok(None);
            };
            let catalog = virtual_bytes(&boot, CATALOG_ADDRESS, CATALOG_ENTRIES * 4)?;
            if Sha256::digest_hex(catalog) != CATALOG_HASH {
                return Err(invalid("USA BGM retail catalog identity mismatch"));
            }
            let binding = virtual_bytes(&boot, 0x124c08, 20)?;
            let setter = virtual_bytes(&boot, 0x1312b0, 16)?;
            let init = virtual_bytes(&boot, 0x131308, 44)?;
            if Sha256::digest_hex(binding)
                != "9826e31b0a81d29e404682f9cdd9903b222c9e76f71370dbf79e27deb7f27cc8"
                || Sha256::digest_hex(setter)
                    != "a0b896ad60ca9f277bc033e52fc37089e781d3353d50d7dd2a78f33e9148ba65"
                || Sha256::digest_hex(init)
                    != "9f2b882e81fc689d730bc91f02a766a10aa1b2fd6173b7267759f585695f52e8"
            {
                return Err(invalid(
                    "USA BGM catalog binding/small-ring Init profile identity mismatch",
                ));
            }
            let mut binding_sha = Sha256::new();
            binding_sha.update(binding);
            binding_sha.update(setter);
            let binding_hash = binding_sha.finish();
            let native_init_hash = work::hash(init);
            let room_table: Arc<[u8]> = virtual_bytes(&boot, 0x146960, 128)?.to_vec().into();
            // Every selected kind and disk comes from the checked source row;
            // the numeric music->disk relation is not the source authority.
            for row in catalog.as_chunks::<4>().0 {
                if row[0] != 0 || row[1] != 0 || u16::from_le_bytes([row[2], row[3]]) == 0 {
                    return Err(invalid(
                        "USA BGM catalog contains an unqualified kind/reserved/disk row",
                    ));
                }
            }
            let payloads = extract_payloads(&boot)?;
            let tables = work::QualifiedTables::from_payloads(
                payloads.each_ref().map(|bytes| bytes.as_slice()),
            )?;
            revision.validate()?;
            self.qualified = Some(Qualified {
                catalog: catalog.to_vec().into(),
                tables,
                boot_revision: revision,
                binding_hash,
                native_init_hash,
                room_table,
            });
            self.attempted = true;
        }
        Ok(self.qualified.as_ref())
    }
    pub(crate) fn service(
        &mut self,
        _source: &dyn AssetSource,
        _secondary: bool,
    ) -> io::Result<Option<Arc<dyn BgmServicePort>>> {
        if self.qualify()?.is_none() {
            return Ok(None);
        }
        Ok(Some(Arc::new(BgmService::new(
            QualifiedBgmInit::usa_small_ring(false),
        )?)))
    }
    pub(crate) fn service_with_sound(
        &mut self,
        source: &dyn AssetSource,
        secondary: bool,
    ) -> io::Result<Option<Arc<dyn BgmServicePort>>> {
        if self.qualify()?.is_none() {
            return Ok(None);
        }
        let sound = super::native_sound_source::cold_work(
            source,
            &self.qualified.as_ref().unwrap().room_table,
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
        if self.qualify()?.is_none() {
            return Ok(None);
        }
        let revision = source.revision()?;
        if expected_revision.is_some_and(|expected| expected != format!("{revision:?}")) {
            return Err(invalid(
                "BGM source changed before preparation; reopen the session",
            ));
        }
        self.qualified.as_ref().unwrap().boot_revision.validate()?;
        if let Some(admission) = self.cache.get(&music).cloned() {
            source.validate_revision(&revision)?;
            return Ok(Some(admission));
        }
        let qualified = self.qualified.as_ref().unwrap();
        let ordinal = music as usize - 1;
        let row = &qualified.catalog[ordinal * 4..ordinal * 4 + 4];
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
        let prepared = Arc::new(work::PreparedSource::prepare(input, &qualified.tables)?);
        let descriptor = Arc::new(BgmSourceDescriptor {
            music,
            build: GameBuild::Usa,
            catalog: BgmCatalogEntryIdentity {
                build: GameBuild::Usa,
                table_address: CATALOG_ADDRESS,
                table_bytes: qualified.catalog.len() as u32,
                table_sha256: work::hash(&qualified.catalog),
                ordinal: ordinal as u32,
                entry_sha256: work::hash(row),
                binding_sha256: qualified.binding_hash,
                native_init_sha256: qualified.native_init_hash,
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
        qualified.boot_revision.validate()?;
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
pub(crate) fn read_boot(path: &Path) -> io::Result<Option<(Vec<u8>, FileRevision)>> {
    let path = if path.is_dir() {
        let mut boots = Vec::new();
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            if entry.file_type()?.is_file()
                && entry
                    .file_name()
                    .to_str()
                    .and_then(build::boot_product)
                    .as_deref()
                    == Some("SLUS-21262")
            {
                boots.push(entry.path());
            }
        }
        match boots.as_slice() {
            [] => return Ok(None),
            [one] => one.clone(),
            _ => return Err(invalid("USA BGM boot executable is ambiguous")),
        }
    } else {
        path.to_owned()
    };
    let revision = FileRevision::capture(&path)?;
    let mut file = File::open(&revision.path)?;
    let mut magic = [0; 4];
    file.read_exact(&mut magic)?;
    let (offset, length) = if magic == *b"\x7fELF" {
        (0, revision.bytes)
    } else {
        let iso = IsoSource::open(&revision.path, BOOT_LIMIT)?;
        let identity = build::identify(&iso)?;
        if identity.build != GameBuild::Usa {
            return Err(invalid("BGM boot source is not USA"));
        }
        let mut boots = iso.root_files.iter().filter(|(name, _)| {
            build::boot_product(name).as_deref() == Some(identity.product_code.as_str())
        });
        let Some((_, extent)) = boots.next() else {
            return Ok(None);
        };
        if boots.next().is_some() {
            return Err(invalid("USA BGM ISO boot executable is ambiguous"));
        }
        (extent.offset, extent.length)
    };
    if length > BOOT_LIMIT {
        return Err(invalid("BGM boot image exceeds 16 MiB"));
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = vec![0; length as usize];
    file.read_exact(&mut bytes)?;
    revision.validate()?;
    if !bytes.starts_with(b"\x7fELF") {
        return Err(invalid("BGM boot source is not ELF"));
    }
    Ok(Some((bytes, revision)))
}
fn u16_at(bytes: &[u8], offset: usize) -> io::Result<u16> {
    bytes
        .get(offset..offset + 2)
        .map(|value| u16::from_le_bytes(value.try_into().unwrap()))
        .ok_or_else(|| invalid("truncated BGM ELF header"))
}
fn u32_at(bytes: &[u8], offset: usize) -> io::Result<u32> {
    bytes
        .get(offset..offset + 4)
        .map(|value| u32::from_le_bytes(value.try_into().unwrap()))
        .ok_or_else(|| invalid("truncated BGM ELF header"))
}
fn virtual_bytes(bytes: &[u8], address: u32, length: usize) -> io::Result<&[u8]> {
    if bytes.get(..7) != Some(&b"\x7fELF\x01\x01\x01"[..]) {
        return Err(invalid("BGM boot must be little-endian ELF32"));
    }
    let phoff = u32_at(bytes, 28)? as usize;
    let entsize = u16_at(bytes, 42)? as usize;
    let count = u16_at(bytes, 44)? as usize;
    if entsize < 32 || count > 128 {
        return Err(invalid("BGM ELF program-header bounds are invalid"));
    }
    let mut selected = None;
    for index in 0..count {
        let entry = phoff
            .checked_add(
                index
                    .checked_mul(entsize)
                    .ok_or_else(|| invalid("BGM ELF header overflow"))?,
            )
            .ok_or_else(|| invalid("BGM ELF header overflow"))?;
        if u32_at(bytes, entry)? != 1 {
            continue;
        }
        let file = u32_at(bytes, entry + 4)? as usize;
        let start = u32_at(bytes, entry + 8)?;
        let size = u32_at(bytes, entry + 16)?;
        if address >= start
            && u64::from(address) + length as u64 <= u64::from(start) + u64::from(size)
        {
            let offset = file
                .checked_add((address - start) as usize)
                .ok_or_else(|| invalid("BGM ELF span overflow"))?;
            let span = bytes
                .get(
                    offset
                        ..offset
                            .checked_add(length)
                            .ok_or_else(|| invalid("BGM ELF span overflow"))?,
                )
                .ok_or_else(|| invalid("BGM ELF span outside file"))?;
            if selected.replace(span).is_some() {
                return Err(invalid("BGM ELF virtual span is ambiguous"));
            }
        }
    }
    selected.ok_or_else(|| invalid("USA BGM catalog span is missing from boot ELF"))
}
fn extract_payloads(boot: &[u8]) -> io::Result<[Vec<u8>; 3]> {
    let commands = [0x6c10_01f0u32, 0x6c40_0300, 0x6c40_0100];
    let mut output: [Vec<u8>; 3] = std::array::from_fn(|_| Vec::new());
    for index in 0..3 {
        let mut prefix = [0; 8];
        prefix[..4].copy_from_slice(&0x0100_0404u32.to_le_bytes());
        prefix[4..].copy_from_slice(&commands[index].to_le_bytes());
        let mut candidates = 0;
        for (offset, header) in boot.windows(8).enumerate().step_by(4) {
            if header != prefix {
                continue;
            }
            candidates += 1;
            if candidates > 128 {
                return Err(invalid("BGM SAC table candidate bound exceeded"));
            }
            if let Some(payload) = boot.get(offset..offset + work::TABLE_LENGTHS[index])
                && Sha256::digest_hex(payload) == work::TABLE_HASHES[index]
            {
                if !output[index].is_empty() {
                    return Err(invalid("BGM SAC reference table is ambiguous"));
                }
                output[index] = payload.to_vec();
            }
        }
        if output[index].is_empty() {
            return Err(invalid(format!(
                "BGM SAC table{index} reference identity mismatch"
            )));
        }
    }
    Ok(output)
}
