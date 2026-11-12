//! The modded disc: replacements applied with `lycoris_formats::rebuild` and
//! served on demand.
//!
//! [`ModdedDisc::build`] runs each replacement against a view of the disc as
//! the earlier ones left it and composes the edits into one
//! [`SplicedFile`] per touched disc file. Nothing is cached and no whole
//! rebuilt file is held: a [`ModdedSource`] answers a read with the base
//! file's bytes at their moved offsets plus the replaced ranges it owns.
//! [`ModLayer`] installs that source under `open_source` for the loaded game's
//! path only.
use lycoris_core::DiskIndex;
use lycoris_formats::{
    packing::{self, PackIndex},
    rebuild::{self, ReplaceOptions},
    revision::SourceRevision,
    source::{AssetSource, SourceLayer},
    spliced::SplicedFile,
    vfs::Address,
};
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

/// One replacement to apply, in order.
#[derive(Debug, Clone, Copy)]
pub struct DiscOperation<'a> {
    pub address: &'a Address,
    pub piece: &'a [u8],
    pub keep_pack_variants: bool,
}

/// What building the modded disc did: per operation, its notes (packed
/// copies overwritten or kept) or why it could not apply.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuildReport {
    /// One entry per operation, in order.
    pub outcomes: Vec<Result<Vec<String>, String>>,
}

/// The touched disc files of one base disc with a mod set applied.
#[derive(Debug, Clone)]
pub struct ModdedDisc {
    files: BTreeMap<DiskIndex, SplicedFile>,
    fingerprint: [u8; 32],
    base_revision: Option<SourceRevision>,
    read_limit: u64,
}

/// The disc as the operations applied so far left it.
struct View<'a> {
    base: &'a dyn AssetSource,
    files: &'a BTreeMap<DiskIndex, SplicedFile>,
    read_limit: u64,
}

impl AssetSource for View<'_> {
    fn indices(&self) -> Vec<DiskIndex> {
        self.base.indices()
    }
    fn size(&self, index: DiskIndex) -> io::Result<u64> {
        match self.files.get(&index) {
            Some(file) => Ok(file.len()),
            None => self.base.size(index),
        }
    }
    fn read_range(&self, index: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        read(
            self.base,
            self.files,
            self.read_limit,
            index,
            offset,
            length,
        )
    }
}

fn read(
    base: &dyn AssetSource,
    files: &BTreeMap<DiskIndex, SplicedFile>,
    read_limit: u64,
    index: DiskIndex,
    offset: u64,
    length: u64,
) -> io::Result<Vec<u8>> {
    match files.get(&index) {
        Some(file) => {
            if length > read_limit {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "read exceeds allocation limit",
                ));
            }
            file.read(base, index, offset, length)
        }
        None => base.read_range(index, offset, length),
    }
}

/// Whether a change to `disk` can alter the pack index.
fn is_pack(disk: DiskIndex) -> bool {
    disk.0 > packing::DISK_BASE
}

impl ModdedDisc {
    /// Apply `operations` in order over `base`. An operation that cannot
    /// apply is skipped whole (none of its files change) and reported; the
    /// rest still apply. `fingerprint` identifies the mod set (it is folded
    /// into the source revision); `limit` bounds each read and rebuild.
    pub fn build(
        base: &dyn AssetSource,
        operations: &[DiscOperation<'_>],
        fingerprint: [u8; 32],
        limit: usize,
    ) -> (Self, BuildReport) {
        let read_limit = limit as u64;
        let mut files: BTreeMap<DiskIndex, SplicedFile> = BTreeMap::new();
        let mut report = BuildReport::default();
        let mut packs: Option<io::Result<PackIndex>> = None;
        for operation in operations {
            let pack_index = packs.get_or_insert_with(|| {
                PackIndex::build(&View {
                    base,
                    files: &files,
                    read_limit,
                })
            });
            let options = ReplaceOptions {
                keep_pack_variants: operation.keep_pack_variants,
                packs: pack_index.as_ref().ok(),
            };
            let outcome = (|| -> io::Result<(BTreeMap<DiskIndex, SplicedFile>, Vec<String>)> {
                let view = View {
                    base,
                    files: &files,
                    read_limit,
                };
                let rebuild = rebuild::replace_at(
                    &view,
                    operation.address,
                    operation.piece,
                    &options,
                    limit,
                )?;
                // Apply to a copy so a failure leaves every file as it was.
                let mut next = files.clone();
                for change in rebuild.changes {
                    let current = match next.get(&change.disk) {
                        Some(file) => file.clone(),
                        None => SplicedFile::identity(base.size(change.disk)?),
                    };
                    next.insert(
                        change.disk,
                        current.splice(&change.splices, change.contents)?,
                    );
                }
                Ok((next, rebuild.notes))
            })();
            match outcome {
                Ok((next, notes)) => {
                    let touched_packs = next
                        .iter()
                        .any(|(disk, file)| is_pack(*disk) && files.get(disk) != Some(file));
                    files = next;
                    if touched_packs {
                        packs = None;
                    }
                    report.outcomes.push(Ok(notes));
                }
                Err(error) => report.outcomes.push(Err(error.to_string())),
            }
        }
        let disc = Self {
            files,
            fingerprint,
            base_revision: base.revision().ok(),
            read_limit,
        };
        (disc, report)
    }

    /// The touched disc files.
    pub fn files(&self) -> &BTreeMap<DiskIndex, SplicedFile> {
        &self.files
    }
    /// No disc file changes.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
    /// The mod set's fingerprint.
    pub fn fingerprint(&self) -> [u8; 32] {
        self.fingerprint
    }
    /// Bytes the modded files hold themselves (the rest is read from the base).
    pub fn owned_bytes(&self) -> u64 {
        self.files.values().map(SplicedFile::owned_bytes).sum()
    }
}

/// A base source with a [`ModdedDisc`] applied.
pub struct ModdedSource {
    base: Box<dyn AssetSource>,
    disc: Arc<ModdedDisc>,
}

impl ModdedSource {
    pub fn new(base: Box<dyn AssetSource>, disc: Arc<ModdedDisc>) -> Self {
        Self { base, disc }
    }
}

impl AssetSource for ModdedSource {
    fn revision(&self) -> io::Result<SourceRevision> {
        Ok(SourceRevision::Modded {
            base: Box::new(self.base.revision()?),
            mods: self.disc.fingerprint,
        })
    }
    fn boot_names(&self) -> Vec<String> {
        self.base.boot_names()
    }
    fn system_cnf(&self) -> io::Result<Option<Vec<u8>>> {
        self.base.system_cnf()
    }
    fn indices(&self) -> Vec<DiskIndex> {
        self.base.indices()
    }
    fn size(&self, index: DiskIndex) -> io::Result<u64> {
        match self.disc.files.get(&index) {
            Some(file) => Ok(file.len()),
            None => self.base.size(index),
        }
    }
    fn read_range(&self, index: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        read(
            self.base.as_ref(),
            &self.disc.files,
            self.disc.read_limit,
            index,
            offset,
            length,
        )
    }
}

/// The installed mod layer: wraps sources opened from the game path the
/// [`ModdedDisc`] was built for, and nothing else.
pub struct ModLayer {
    path: PathBuf,
    disc: Arc<ModdedDisc>,
}

impl ModLayer {
    pub fn new(path: &Path, disc: Arc<ModdedDisc>) -> Self {
        Self {
            path: std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()),
            disc,
        }
    }
    pub fn disc(&self) -> &Arc<ModdedDisc> {
        &self.disc
    }
}

impl SourceLayer for ModLayer {
    fn wrap(&self, path: &Path, base: Box<dyn AssetSource>) -> io::Result<Box<dyn AssetSource>> {
        let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if canonical != self.path {
            return Ok(base);
        }
        // The disc must be the one the mods were built against.
        if let (Some(built), Ok(current)) = (&self.disc.base_revision, base.revision())
            && *built != current
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "source changed; reopen and prepare again",
            ));
        }
        Ok(Box::new(ModdedSource::new(base, Arc::clone(&self.disc))))
    }
}
