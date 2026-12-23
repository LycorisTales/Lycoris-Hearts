//! The modded disc: replacements applied with `lycoris_formats::rebuild` and
//! served on demand.
//!
//! [`ModdedDisc::build`] runs each replacement against a view of the disc as
//! the earlier ones left it and composes the edits into one
//! [`SplicedFile`] per touched disc file. Nothing is cached and no whole
//! rebuilt file is held: a [`ModdedSource`] answers a read with the base
//! file's bytes at their moved offsets plus the replaced ranges it owns.
//! [`ModLayer`] installs that source under `open_source` for the loaded game's
//! path, and gives any other disc opened that way (the other-language voice
//! disc) the sound clips tagged for its voice language.
use crate::{manifest::Language, resolve::Piece};
use lycoris_core::DiskIndex;
use lycoris_formats::{
    packing::{self, PackIndex},
    rebuild::{self, Rebuild, ReplaceOptions, Target},
    revision::SourceRevision,
    slz,
    source::{AssetSource, SourceLayer},
    spliced::{PieceRead, SplicedFile},
    vfs::Step,
};
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

/// An edit of the bytes a target holds: the bytes in, the edited bytes out.
pub type Edit = dyn Fn(&[u8]) -> io::Result<Vec<u8>> + Send + Sync;

/// What one operation does to its target.
#[derive(Clone, Copy)]
pub enum DiscChange<'a> {
    /// The piece takes the target's place.
    Replace(&'a Piece),
    /// The target's bytes (decoded when they are a one-block SLZ chain)
    /// are edited and stored back.
    Edit(&'a Edit),
    /// The piece is added under the target (a new sound clip's alias, a new
    /// entity entry's number, a new member of an indexed file, a new internal
    /// slot), with the new entry's alias for a table that has an alias table
    /// ([`rebuild::add_target`]).
    Add {
        piece: &'a Piece,
        alias: Option<u32>,
    },
    /// A new model under the target's number, built from model `from`, with
    /// its battle sets when `battle`.
    AddModel {
        piece: &'a Piece,
        from: usize,
        battle: bool,
    },
}

/// One replacement or edit to apply, in order.
#[derive(Clone, Copy)]
pub struct DiscOperation<'a> {
    pub target: &'a Target,
    pub change: DiscChange<'a>,
    pub keep_pack_variants: bool,
}

/// `target` with one more step below it.
fn with_step(target: &Target, step: Step) -> io::Result<Target> {
    let mut target = target.clone();
    match &mut target {
        Target::Vfs(address) => address.steps.push(step),
        Target::External { steps, .. } => steps.push(step),
        Target::Sound { .. } => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a sound clip has no compressed block to edit",
            ));
        }
    }
    Ok(target)
}

/// Apply `edit` to what `target` holds in `view` and rebuild around it. A
/// one-block SLZ chain is edited decoded and stored back as a stored block,
/// never recompressed.
fn apply_edit(
    view: &dyn AssetSource,
    target: &Target,
    edit: &Edit,
    options: &ReplaceOptions<'_>,
    limit: usize,
) -> io::Result<Rebuild> {
    let current = rebuild::read_target(view, target, limit)?;
    if !is_slz(&current) {
        let edited = edit(&current)?;
        return rebuild::replace_target(view, target, &edited, options, limit);
    }
    let blocks = slz::decode_chain(&current, limit, 1024)?;
    let [decoded] = blocks.as_slice() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "the target holds {} SLZ blocks; name the one to edit (~0 to ~{})",
                blocks.len(),
                blocks.len().saturating_sub(1)
            ),
        ));
    };
    let edited = edit(decoded)?;
    rebuild::replace_target(
        view,
        &with_step(target, Step::Decompress(0))?,
        &edited,
        options,
        limit,
    )
}

/// Whether `head` starts a valid SLZ block.
fn is_slz(head: &[u8]) -> bool {
    matches!(head.get(..3), Some(b"SLZ") | Some(b"SLE")) && slz::Header::parse(head).is_ok()
}

/// A whole disc file replaced by a piece read in place, when the piece can
/// stand as the file as it is (not a raw piece for an SLZ file, which is
/// stored into a block in memory instead).
fn streamed_whole_file(
    view: &dyn AssetSource,
    operation: &DiscOperation<'_>,
) -> io::Result<Option<SplicedFile>> {
    let (Target::Vfs(address), DiscChange::Replace(Piece::Stream(file))) =
        (operation.target, operation.change)
    else {
        return Ok(None);
    };
    if address.region.is_some() || !address.steps.is_empty() {
        return Ok(None);
    }
    rebuild::check_whole_file(address.disk)?;
    let size = view.size(address.disk)?;
    let base_head = view.read_range(address.disk, 0, size.min(16))?;
    if is_slz(&base_head) && !is_slz(&file.head(16)?) {
        return Ok(None);
    }
    let piece: Arc<dyn PieceRead> = Arc::clone(file) as Arc<dyn PieceRead>;
    Ok(Some(SplicedFile::streamed(piece)))
}

/// Whether `operation` can touch a packed copy: packs hold copies of entity
/// entries only, so only a change at an entry or a new model can.
fn reaches_packs(operation: &DiscOperation<'_>) -> bool {
    matches!(operation.change, DiscChange::AddModel { .. })
        || matches!(operation.target, Target::Vfs(address) if address.region.is_some())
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
    /// Overrides compiled with this disc's font, separate from file data.
    pub(crate) person_form_names: BTreeMap<u32, [u8; 32]>,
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
            // The index reads every pack's table, so it is built only for a
            // change that can reach a packed copy.
            let pack_index = reaches_packs(operation).then(|| {
                &*packs.get_or_insert_with(|| {
                    PackIndex::build(&View {
                        base,
                        files: &files,
                        read_limit,
                    })
                })
            });
            let options = ReplaceOptions {
                keep_pack_variants: operation.keep_pack_variants,
                packs: pack_index.and_then(|index| index.as_ref().ok()),
            };
            let outcome = (|| -> io::Result<(BTreeMap<DiskIndex, SplicedFile>, Vec<String>)> {
                let view = View {
                    base,
                    files: &files,
                    read_limit,
                };
                if let Some(file) = streamed_whole_file(&view, operation)? {
                    let mut next = files.clone();
                    next.insert(operation.target.disk(), file);
                    return Ok((next, Vec::new()));
                }
                let rebuild = match operation.change {
                    DiscChange::Replace(piece) => rebuild::replace_target(
                        &view,
                        operation.target,
                        &piece.bytes()?,
                        &options,
                        limit,
                    )?,
                    DiscChange::Edit(edit) => {
                        apply_edit(&view, operation.target, edit, &options, limit)?
                    }
                    DiscChange::AddModel {
                        piece,
                        from,
                        battle,
                    } => match operation.target {
                        Target::Vfs(address) => {
                            let Some((0, Some(number))) = address.region else {
                                return Err(io::Error::new(
                                    io::ErrorKind::InvalidInput,
                                    "a new model is named <disc>#0.<number>",
                                ));
                            };
                            rebuild::add_entity_model(
                                &view,
                                address.disk,
                                number,
                                from,
                                &piece.bytes()?,
                                battle,
                                options.packs,
                                limit,
                            )?
                        }
                        _ => {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidInput,
                                "a new model is named <disc>#0.<number>",
                            ));
                        }
                    },
                    DiscChange::Add { piece, alias } => rebuild::add_target(
                        &view,
                        operation.target,
                        &piece.bytes()?,
                        alias,
                        &options,
                        limit,
                    )?,
                };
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
            person_form_names: BTreeMap::new(),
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
    /// Serve `bytes` as the whole of `disk`, a file the disc does not have.
    pub fn add_file(&mut self, disk: DiskIndex, bytes: Arc<[u8]>) {
        self.files.insert(disk, SplicedFile::owned(bytes));
    }
    /// No file changes or overrides on this source.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.person_form_names.is_empty()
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
    fn person_form_name(&self, form: u32) -> Option<[u8; 32]> {
        self.disc
            .person_form_names
            .get(&form)
            .copied()
            .or_else(|| self.base.person_form_name(form))
    }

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

/// The voice language of a disc (English or Japanese), read from the base
/// disc; `None` when it cannot tell.
pub type VoiceLanguageOf = Arc<dyn Fn(&dyn AssetSource) -> Option<Language> + Send + Sync>;
/// Where the layer writes what it finds after the game load (one line each).
pub type ModLog = Arc<dyn Fn(&str) + Send + Sync>;

/// A sound clip for whichever disc speaks its language.
#[derive(Debug, Clone)]
pub struct VoiceOperation {
    pub target: Target,
    pub piece: Piece,
    /// A new clip rather than a replacement.
    pub add: bool,
    pub language: Language,
    /// `mod file: target`, for the log.
    pub label: String,
}

/// The sound clips for discs other than the game's own, built the first
/// time such a disc is opened.
pub struct OtherDiscs {
    pub operations: Vec<VoiceOperation>,
    pub voice_language: VoiceLanguageOf,
    pub log: ModLog,
    pub fingerprint: [u8; 32],
    pub limit: usize,
}

impl OtherDiscs {
    /// The clips for `base` (at `path`), or `None` when none apply.
    fn build(&self, path: &Path, base: &dyn AssetSource) -> Option<Arc<ModdedDisc>> {
        let language = (self.voice_language)(base)?;
        let chosen: Vec<&VoiceOperation> = self
            .operations
            .iter()
            .filter(|operation| operation.language.covers(language))
            .collect();
        if chosen.is_empty() {
            return None;
        }
        let operations: Vec<DiscOperation<'_>> = chosen
            .iter()
            .map(|operation| DiscOperation {
                target: &operation.target,
                change: if operation.add {
                    DiscChange::Add {
                        piece: &operation.piece,
                        alias: None,
                    }
                } else {
                    DiscChange::Replace(&operation.piece)
                },
                keep_pack_variants: false,
            })
            .collect();
        let (disc, report) = ModdedDisc::build(base, &operations, self.fingerprint, self.limit);
        let mut applied = 0usize;
        for (operation, outcome) in chosen.iter().zip(report.outcomes) {
            match outcome {
                Ok(_) => applied += 1,
                Err(error) => (self.log)(&format!(
                    "mods: problem: {}: {error} (on {})",
                    operation.label,
                    path.display()
                )),
            }
        }
        (self.log)(&format!(
            "mods: {applied} of {} sound clips applied to the {} voice disc {}",
            chosen.len(),
            match language {
                Language::Japanese => "Japanese",
                _ => "English",
            },
            path.display()
        ));
        (!disc.is_empty()).then(|| Arc::new(disc))
    }
}

/// A disc other than the game's, as the layer last built it.
struct Built {
    revision: Option<SourceRevision>,
    disc: Option<Arc<ModdedDisc>>,
}

/// The installed mod layer: wraps sources opened from the game path the
/// [`ModdedDisc`] was built for, and gives other discs the sound clips for
/// their voice language ([`ModLayer::with_other_discs`]).
pub struct ModLayer {
    path: PathBuf,
    disc: Arc<ModdedDisc>,
    others: Option<OtherDiscs>,
    built: Mutex<BTreeMap<PathBuf, Built>>,
}

impl ModLayer {
    pub fn new(path: &Path, disc: Arc<ModdedDisc>) -> Self {
        Self {
            path: std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()),
            disc,
            others: None,
            built: Mutex::new(BTreeMap::new()),
        }
    }
    /// Also give every other disc opened through `open_source` the sound
    /// clips tagged for its voice language.
    #[must_use]
    pub fn with_other_discs(mut self, others: OtherDiscs) -> Self {
        self.others = (!others.operations.is_empty()).then_some(others);
        self
    }
    pub fn disc(&self) -> &Arc<ModdedDisc> {
        &self.disc
    }
}

impl SourceLayer for ModLayer {
    fn wrap(&self, path: &Path, base: Box<dyn AssetSource>) -> io::Result<Box<dyn AssetSource>> {
        let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if canonical != self.path {
            let Some(others) = &self.others else {
                return Ok(base);
            };
            let revision = base.revision().ok();
            let mut built = self.built.lock().unwrap_or_else(PoisonError::into_inner);
            let disc = match built.get(&canonical) {
                Some(entry) if entry.revision == revision => entry.disc.clone(),
                _ => {
                    let disc = others.build(&canonical, base.as_ref());
                    built.insert(
                        canonical,
                        Built {
                            revision,
                            disc: disc.clone(),
                        },
                    );
                    disc
                }
            };
            return Ok(match disc {
                Some(disc) => Box::new(ModdedSource::new(base, disc)),
                None => base,
            });
        }
        if self.disc.is_empty() {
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
