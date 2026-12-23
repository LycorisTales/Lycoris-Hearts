//! Resolving the mod set: switches, duplicate ids, `requires`, targets,
//! clashes, and the operations to apply in order.
//!
//! Nothing here stops the game: a mod or a `[[replace]]` that cannot be used is
//! skipped and reported.
use crate::{
    discover::FoundMod,
    manifest::{Addition, Language, PatchEdit, Release},
    package::{ContentHasher, ModPackage, StreamedFile},
    sources::{self, SourceKind},
};
use lycoris_core::digest::Digest;
use lycoris_formats::{
    rebuild::Target,
    spliced::PieceRead,
    vfs::{Address, Step},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    sync::Arc,
};

/// One mod as the Mods page and the log show it.
#[derive(Clone, Debug, serde::Serialize)]
pub struct ModStatus {
    pub file_name: String,
    /// The manifest's id, or the file name when the manifest failed. On/off
    /// switches are keyed by this.
    pub id: String,
    /// The manifest's name, or the file name when the manifest failed.
    pub name: String,
    /// Empty when the manifest failed.
    pub version: String,
    pub author: Option<String>,
    pub description: Option<String>,
    pub requires: Vec<String>,
    /// Port features the mod switches on (`features`).
    pub features: Vec<String>,
    /// Feature settings (`[global-friend-exp] percent = 50`): feature -> key
    /// -> number.
    pub settings: BTreeMap<String, BTreeMap<String, i64>>,
    /// The release the whole mod is for (`release`), if it names one.
    pub release: Option<Release>,
    /// Save slots do not record the mod (`save_safe`).
    pub save_safe: bool,
    /// The user's switch (not in the disabled set).
    pub enabled: bool,
    /// Actually applied.
    pub active: bool,
    /// Why the mod is not active.
    pub reason: Option<String>,
    /// Manifest warnings (unknown keys and the like).
    pub warnings: Vec<String>,
    /// For active mods: the content hash (`package::ContentHasher`).
    pub content_hash: Option<[u8; 32]>,
}

/// A resource compiled into the game (or read from code) that a mod can
/// replace under a `builtin/` name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Builtin {
    /// `builtin/boot/enix-logo`: a PNG drawn in place of the boot logo.
    EnixLogo,
    /// `builtin/ui/settings-text`: lines of `settings_text.toml`.
    SettingsText,
    /// `builtin/kh2/sounds`: the sound clips of feature `kh2-combo`.
    Kh2Sounds,
    /// `builtin/kh2/effects`: the effect table of feature `kh2-combo`.
    Kh2Effects,
    /// `builtin/kh2/command-menu`: the battle command menu's art of feature
    /// `kh2-combo`.
    Kh2CommandMenu,
    /// One UTF-8 name for Cornelia's day (1) or night (2) form.
    PersonFormName(u32),
}

impl Builtin {
    /// Every built-in target and its name.
    pub const ALL: [(&'static str, Builtin); 7] = [
        ("builtin/boot/enix-logo", Builtin::EnixLogo),
        ("builtin/ui/settings-text", Builtin::SettingsText),
        ("builtin/kh2/sounds", Builtin::Kh2Sounds),
        ("builtin/kh2/effects", Builtin::Kh2Effects),
        ("builtin/kh2/command-menu", Builtin::Kh2CommandMenu),
        ("builtin/names/cornelia", Builtin::PersonFormName(1)),
        ("builtin/names/rachel", Builtin::PersonFormName(2)),
    ];
}

/// What an operation replaces.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModTarget {
    /// Data on the disc.
    Disc(Target),
    /// A built-in resource.
    Builtin(Builtin),
    /// `item:<number>`: one record of the item parameter table.
    Item(u32),
    /// `equipment:<number>`: a new equipment entity past the disc's, whose
    /// piece is its model (what `<disc>#0.1` holds for the disc's own).
    Equipment(u32),
}

/// The bytes an operation supplies: held, or read in place when asked for
/// (a whole disc file from a folder file or a stored zip member).
#[derive(Clone, Debug)]
pub enum Piece {
    Bytes(Arc<[u8]>),
    Stream(Arc<StreamedFile>),
}

impl Piece {
    pub fn len(&self) -> u64 {
        match self {
            Self::Bytes(bytes) => bytes.len() as u64,
            Self::Stream(file) => file.len(),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// The whole piece in memory (a streamed piece is read now).
    pub fn bytes(&self) -> io::Result<Arc<[u8]>> {
        match self {
            Self::Bytes(bytes) => Ok(Arc::clone(bytes)),
            Self::Stream(file) => Ok(file.read(0, file.len())?.into()),
        }
    }
}

/// What an operation does to its target.
#[derive(Clone, Debug)]
pub enum Change {
    /// `[[replace]]`: the piece takes the target's place.
    Replace(Piece),
    /// `[[patch]]`: an edit of what the target holds.
    Patch(PatchEdit),
    /// `[[add]]`: the piece under a new name: a sound clip's alias
    /// (`sound:<kind>/<alias>`) or an entity entry's number
    /// (`<disc>#<kind>.<number>`).
    Add(Piece),
    /// `[[add]]` of a model (`<disc>#0.<number>`): the package (or a whole
    /// model entry), with model `from`'s animations, attributes and collision.
    AddModel {
        piece: Piece,
        from: u32,
        battle: bool,
    },
    /// `[[replace]]` with a source file (an `.evds` script, a `.txt` message
    /// text): compiled at load onto what the target holds then
    /// ([`crate::edits`]), so a compile error skips only this piece.
    Source { kind: SourceKind, text: Arc<str> },
    /// `items = "items.toml"`: its records go into the item table (disc file
    /// 23) or, with `names`, its names into the name table (24).
    Items {
        items: Arc<sources::ItemSources>,
        names: bool,
    },
}

impl Change {
    /// Whether the change takes the target's place (a piece or a compiled
    /// source), so two of them on one target clash.
    fn replaces(&self) -> bool {
        matches!(self, Self::Replace(_) | Self::Source { .. })
    }
}

/// One replacement, patch or addition to apply.
#[derive(Clone, Debug)]
pub struct Operation {
    /// Index into [`Resolution::mods`].
    pub mod_index: usize,
    /// 0-based index of the entry in its list (`[[replace]]`, `[[patch]]` or
    /// `[[add]]`) of that mod's manifest.
    pub replace_index: usize,
    /// The target as written.
    pub target: String,
    /// The target, parsed.
    pub what: ModTarget,
    pub change: Change,
    pub keep_pack_variants: bool,
    /// For a sound clip: the voice language it is for (kind 5 defaults to
    /// both). `None` for every other target.
    pub language: Option<Language>,
    /// `release`: the disc this piece is for (`None`: every disc).
    pub release: Option<Release>,
    /// For a new story line (`[[add]]` of a kind-3 clip): who speaks it, as
    /// the voice cast table names them.
    pub speaker: Option<String>,
    /// For an `[[add]]` of a battle set or an indexed member with an alias
    /// table: the new entry's alias.
    pub alias: Option<u32>,
}

impl Operation {
    /// The piece of a `[[replace]]`.
    pub fn piece(&self) -> Option<&Piece> {
        match &self.change {
            Change::Replace(piece) | Change::Add(piece) | Change::AddModel { piece, .. } => {
                Some(piece)
            }
            _ => None,
        }
    }
    /// Whether `self` and a later `other` change the same thing, so only the
    /// later applies: replacements of one target (for a sound clip, in one
    /// language), or patches of one field, byte range or message.
    fn clashes_with(&self, other: &Operation) -> bool {
        if self.what != other.what {
            return false;
        }
        match (&self.change, &other.change) {
            (a, b) if a.replaces() && b.replaces() => {
                self.language == other.language
                    && (self.release == other.release
                        || self.release.is_none()
                        || other.release.is_none())
                    // Resolve these after validating each text against the
                    // session. Invalid text must not hide an earlier value.
                    && !matches!(
                        self.what,
                        ModTarget::Builtin(Builtin::SettingsText | Builtin::PersonFormName(_))
                    )
            }
            (Change::Patch(a), Change::Patch(b)) => a.part() == b.part(),
            (Change::Add(_), Change::Add(_)) => self.language == other.language,
            (Change::AddModel { .. }, Change::AddModel { .. }) => true,
            _ => false,
        }
    }
}

/// Two operations on the same target (for a sound clip, also the same
/// language): the later mod's wins, the earlier one is dropped.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Clash {
    pub winner: usize,
    pub winner_target: String,
    pub loser: usize,
    pub loser_target: String,
}

/// Two operations where one address holds the other (`1207#0.1` and
/// `1207#0.1/1`): both apply, in order, so a later parent replacement
/// overwrites an earlier child edit.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Overlap {
    pub earlier: usize,
    pub earlier_target: String,
    pub later: usize,
    pub later_target: String,
    /// Whether the later operation's address holds the earlier one's.
    pub later_is_parent: bool,
}

/// Something not applied. `mod_index` is `None` only for entries no mod owns;
/// `target` is `None` when the whole mod was skipped.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Skipped {
    pub mod_index: Option<usize>,
    pub target: Option<String>,
    pub reason: String,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Resolution {
    /// Every found mod, in mod order.
    pub mods: Vec<ModStatus>,
    /// In application order: mod order, then `[[replace]]` order.
    #[serde(skip)]
    pub operations: Vec<Operation>,
    pub clashes: Vec<Clash>,
    pub overlaps: Vec<Overlap>,
    /// Whole mods skipped (not counting ones switched off) and `[[replace]]`
    /// entries skipped.
    pub skipped: Vec<Skipped>,
    /// Digest over the active mods' ids, versions and content hashes, in order.
    pub fingerprint: [u8; 32],
}

impl Resolution {
    /// No operations to apply.
    pub fn is_empty(&self) -> bool {
        self.operations.is_empty()
    }

    fn mod_label(&self, index: usize) -> String {
        self.mods
            .get(index)
            .map_or_else(|| format!("mod {index}"), |m| format!("`{}`", m.file_name))
    }

    /// Lines for the log.
    pub fn summary(&self) -> Vec<String> {
        let active = self.mods.iter().filter(|m| m.active).count();
        let mut lines = vec![format!(
            "mods: {} found, {} active, {} replacements",
            self.mods.len(),
            active,
            self.operations.len()
        )];
        for m in &self.mods {
            let state = if m.active {
                "active".to_owned()
            } else {
                format!("inactive: {}", m.reason.as_deref().unwrap_or("unknown"))
            };
            let version = if m.version.is_empty() {
                String::new()
            } else {
                format!(" {}", m.version)
            };
            lines.push(format!(
                "mod `{}` ({}{}): {}",
                m.file_name, m.id, version, state
            ));
            for warning in &m.warnings {
                lines.push(format!("  warning: {warning}"));
            }
        }
        for clash in &self.clashes {
            lines.push(format!(
                "clash on {}: {} wins over {}",
                clash.winner_target,
                self.mod_label(clash.winner),
                self.mod_label(clash.loser)
            ));
        }
        for overlap in &self.overlaps {
            lines.push(format!(
                "overlap: {} {} then {} {} (both apply, in that order)",
                self.mod_label(overlap.earlier),
                overlap.earlier_target,
                self.mod_label(overlap.later),
                overlap.later_target
            ));
        }
        for skipped in &self.skipped {
            let Some(target) = &skipped.target else {
                continue; // already on the mod's line
            };
            let owner = skipped
                .mod_index
                .map_or_else(|| "?".to_owned(), |i| self.mod_label(i));
            lines.push(format!("skipped {owner} {target}: {}", skipped.reason));
        }
        lines
    }
}

/// Whether `a` holds `b` (or is it), for disc targets.
fn target_holds(a: &ModTarget, b: &ModTarget) -> bool {
    match (a, b) {
        (ModTarget::Disc(Target::Vfs(a)), ModTarget::Disc(Target::Vfs(b))) => holds(a, b),
        (
            ModTarget::Disc(Target::External {
                disk,
                member,
                steps,
            }),
            ModTarget::Disc(Target::External {
                disk: other_disk,
                member: other_member,
                steps: other_steps,
            }),
        ) => disk == other_disk && member == other_member && other_steps.starts_with(steps),
        _ => false,
    }
}

/// Whether `a` holds `b` (or is it): the same file, and `a`'s region and steps
/// lead to `b`'s.
fn holds(a: &Address, b: &Address) -> bool {
    if a.disk != b.disk {
        return false;
    }
    match (a.region, b.region) {
        (None, _) => a.steps.is_empty() || (b.region.is_none() && b.steps.starts_with(&a.steps)),
        (Some(_), None) => false,
        (Some(ra), Some(rb)) => ra == rb && b.steps.starts_with(&a.steps),
    }
}

/// Parse and check a target. `Err` is the reason it is skipped.
fn parse_target(target: &str) -> Result<ModTarget, String> {
    if let Some(record) = target.strip_prefix("item:") {
        return record
            .parse()
            .map(ModTarget::Item)
            .map_err(|_| format!("`{record}` is not an item number"));
    }
    if let Some(number) = target.strip_prefix("equipment:") {
        let first = lycoris_formats::datacenter::ADDED_EQUIPMENT_FIRST;
        let last = lycoris_formats::datacenter::ADDED_EQUIPMENT_LAST;
        return match number.parse() {
            Ok(number) if (first..=last).contains(&number) => Ok(ModTarget::Equipment(number)),
            _ => Err(format!(
                "`{number}` is not an added equipment number ({first} to {last})"
            )),
        };
    }
    if target.starts_with("builtin/") {
        return Builtin::ALL
            .iter()
            .find(|(name, _)| *name == target)
            .map(|&(_, builtin)| ModTarget::Builtin(builtin))
            .ok_or_else(|| {
                format!(
                    "unknown built-in target; the built-in targets are {}",
                    Builtin::ALL.map(|(name, _)| name).join(", ")
                )
            });
    }
    if !target.starts_with(|c: char| c.is_ascii_digit()) && !target.starts_with("sound:") {
        // A friendly name (`characters/jack/model-1`): its exact address.
        let address = crate::catalog::resolve(target)?;
        return parse_target(&address);
    }
    let parsed: Target = target
        .parse()
        .map_err(|e: io::Error| format!("not a valid address ({e})"))?;
    if parsed.steps().iter().any(|s| matches!(s, Step::Segment(_))) {
        return Err("a chain segment is not replaced on its own; replace the Kods member that holds the chain".to_owned());
    }
    if let Target::Vfs(address) = &parsed
        && let Some((_, None)) = address.region
    {
        return Err("a whole kind region is not a target; name an entry (1207#0.1) or the whole file (1207)".to_owned());
    }
    Ok(ModTarget::Disc(parsed))
}

/// The language an operation on `what` carries, from the manifest's
/// `language`. `Err` is the reason it is skipped.
fn operation_language(
    what: &ModTarget,
    language: Option<Language>,
) -> Result<Option<Language>, String> {
    match what {
        // Kinds 0 to 4 are voices; kind 5 is the event sound banks.
        ModTarget::Disc(Target::Sound { kind, .. }) => match language {
            Some(language) => Ok(Some(language)),
            None if *kind <= 4 => Err(
                "a voice clip needs language = \"english\", \"japanese\" or \"both\"".to_owned(),
            ),
            None => Ok(Some(Language::Both)),
        },
        _ => match language {
            Some(_) => Err("language is only for sound clips (sound:kind/alias)".to_owned()),
            None => Ok(None),
        },
    }
}

/// Whether an `[[add]]` can name `what`: a sound clip, an entity entry, a
/// member of a file disc 5 indexes, or an internal slot below a member or a
/// disc file (`…/<slot>`, or `…/<slot>~0` for the slot given decompressed).
fn is_addable(what: &ModTarget) -> bool {
    if matches!(what, ModTarget::Equipment(_)) {
        return true;
    }
    let ModTarget::Disc(target) = what else {
        return false;
    };
    match target.steps() {
        [] => match target {
            Target::Sound { .. } | Target::External { .. } => true,
            Target::Vfs(address) => matches!(address.region, Some((_, Some(_)))),
        },
        [.., Step::Internal(_)] | [.., Step::Internal(_), Step::Decompress(0)] => true,
        _ => false,
    }
}

/// Whether `what` replaces a whole disc file, whose piece can be read in
/// place.
fn is_whole_file(what: &ModTarget) -> bool {
    matches!(
        what,
        ModTarget::Disc(Target::Vfs(Address { region: None, steps, .. })) if steps.is_empty()
    )
}

/// Work out which mods apply and the operations they make, without knowing
/// the disc: a mod's `release` is not checked ([`resolve_for_release`]).
pub fn resolve(found: Vec<FoundMod>, disabled: &BTreeSet<String>) -> Resolution {
    resolve_inner(found, disabled, None)
}

/// [`resolve`] for a disc of release `disc` (`None`: a disc that is neither
/// release, or one that could not be identified): a mod whose `release`
/// names another release is not used, with the reason "for the USA release"
/// (not a problem: the mod is fine, the disc is another).
pub fn resolve_for_release(
    found: Vec<FoundMod>,
    disabled: &BTreeSet<String>,
    disc: Option<Release>,
) -> Resolution {
    resolve_inner(found, disabled, Some(disc))
}

/// Whether `operation` creates something `other` lies in (or is): a
/// replacement inside a member the same mod adds applies after the add.
fn creates(add: &Operation, other: &ModTarget) -> bool {
    target_holds(&add.what, other)
}

fn resolve_inner(
    found: Vec<FoundMod>,
    disabled: &BTreeSet<String>,
    disc: Option<Option<Release>>,
) -> Resolution {
    let mut mods = Vec::with_capacity(found.len());
    let mut skipped = Vec::new();
    let mut first_by_id: BTreeMap<String, usize> = BTreeMap::new();
    let mut manifest_bytes = Vec::with_capacity(found.len());

    for (index, entry) in found.iter().enumerate() {
        let (id, name, version, author, description, requires, features, warnings) =
            match &entry.manifest {
                Ok(m) => (
                    m.id.clone(),
                    m.name.clone(),
                    m.version.clone(),
                    m.author.clone(),
                    m.description.clone(),
                    m.requires.clone(),
                    m.features.clone(),
                    m.warnings.clone(),
                ),
                Err(_) => (
                    entry.file_name.clone(),
                    entry.file_name.clone(),
                    String::new(),
                    None,
                    None,
                    Vec::new(),
                    Vec::new(),
                    Vec::new(),
                ),
            };
        let (settings, release, save_safe) = match &entry.manifest {
            Ok(m) => (m.settings.clone(), m.release, m.save_safe),
            Err(_) => (BTreeMap::new(), None, false),
        };
        let enabled = !disabled.contains(&id);
        // The raw manifest feeds the content hash.
        let bytes = match (&entry.package, &entry.manifest) {
            (Ok(package), Ok(_)) => Some(package.read_manifest()),
            _ => None,
        };
        // A mod for another release is fine, just not for this disc: it is
        // not used, and that is not a problem to report.
        let other_release = match (disc, release) {
            (Some(disc), Some(release)) if disc != Some(release) => Some(release),
            _ => None,
        };
        let reason = match (&entry.manifest, &bytes) {
            (Err(e), _) => Some(e.clone()),
            (Ok(_), Some(Err(e))) => Some(format!("mod.toml cannot be read again: {e}")),
            (Ok(_), _) => match first_by_id.get(&id) {
                Some(&first) => Some(format!(
                    "the id `{id}` is already used by `{}`",
                    found[first].file_name
                )),
                None => {
                    first_by_id.insert(id.clone(), index);
                    if !enabled {
                        Some("switched off".to_owned())
                    } else {
                        other_release.map(|release| format!("for the {} release", release.name()))
                    }
                }
            },
        };
        manifest_bytes.push(bytes.and_then(Result::ok));
        if let Some(reason) = &reason
            && enabled
            && other_release.is_none()
        {
            skipped.push(Skipped {
                mod_index: Some(index),
                target: None,
                reason: reason.clone(),
            });
        }
        mods.push(ModStatus {
            file_name: entry.file_name.clone(),
            id,
            name,
            version,
            author,
            description,
            requires,
            features,
            settings,
            release,
            save_safe,
            enabled,
            active: reason.is_none(),
            reason,
            warnings,
            content_hash: None,
        });
    }

    // `requires`, to a fixed point so a skip carries down a chain.
    loop {
        let active: BTreeSet<&str> = mods
            .iter()
            .filter(|m| m.active)
            .map(|m| m.id.as_str())
            .collect();
        let mut drop = Vec::new();
        for (index, m) in mods.iter().enumerate() {
            if !m.active {
                continue;
            }
            if let Some(missing) = m.requires.iter().find(|r| !active.contains(r.as_str())) {
                let why = match first_by_id.get(missing).map(|&i| &mods[i]) {
                    None => "which is not in the mods folder".to_owned(),
                    Some(other) if !other.enabled => "which is switched off".to_owned(),
                    Some(other) => format!(
                        "which is not active: {}",
                        other.reason.as_deref().unwrap_or("skipped")
                    ),
                };
                drop.push((index, format!("requires `{missing}`, {why}")));
            }
        }
        if drop.is_empty() {
            break;
        }
        for (index, reason) in drop {
            mods[index].active = false;
            mods[index].reason = Some(reason.clone());
            skipped.push(Skipped {
                mod_index: Some(index),
                target: None,
                reason,
            });
        }
    }

    // Operations, content hashes and clashes.
    let mut operations: Vec<Operation> = Vec::new();
    let mut clashes = Vec::new();
    let mut overlaps = Vec::new();
    for (index, entry) in found.iter().enumerate() {
        if !mods[index].active {
            continue;
        }
        let (Ok(package), Ok(manifest)) = (&entry.package, &entry.manifest) else {
            continue;
        };
        let Some(bytes) = &manifest_bytes[index] else {
            continue;
        };
        let mut hasher = ContentHasher::new(bytes);
        // This mod's operations by list; pushed below in application order.
        let mut replace_ops: Vec<Operation> = Vec::new();
        let mut add_ops: Vec<Operation> = Vec::new();
        for (replace_index, replace) in manifest.replaces.iter().enumerate() {
            let parsed = parse_target(&replace.target);
            let piece = load_piece(package, parsed.as_ref().ok(), &replace.file);
            hash_piece(&mut hasher, &replace.file, &piece);
            let mut skip = |reason: String| {
                skipped.push(Skipped {
                    mod_index: Some(index),
                    target: Some(replace.target.clone()),
                    reason,
                });
            };
            let what = match parsed {
                Ok(what) => what,
                Err(reason) => {
                    skip(reason);
                    continue;
                }
            };
            let language = match operation_language(&what, replace.language) {
                Ok(language) => language,
                Err(reason) => {
                    skip(reason);
                    continue;
                }
            };
            let piece = match piece {
                Ok(piece) => piece,
                Err(reason) => {
                    skip(reason);
                    continue;
                }
            };
            if matches!(what, ModTarget::Item(_)) {
                skip(
                    "an item record is changed with [[patch]] or `items`; replace the whole table \
                     as `23`"
                        .to_owned(),
                );
                continue;
            }
            if matches!(what, ModTarget::Equipment(_)) {
                skip("an added equipment model is an [[add]]".to_owned());
                continue;
            }
            // A source file stands for the bytes it compiles to (disc
            // targets only; a built-in takes its file as it is).
            let source = match (&what, sources::kind_of(&replace.file)) {
                (ModTarget::Disc(_), Some(SourceKind::Items)) => {
                    skip(
                        "an items.toml is named by the top-level `items` key, not a [[replace]]"
                            .to_owned(),
                    );
                    continue;
                }
                (ModTarget::Disc(_), Some(kind)) => match source_text(&piece, &replace.file) {
                    Ok(text) => Some(Change::Source { kind, text }),
                    Err(reason) => {
                        skip(reason);
                        continue;
                    }
                },
                _ => None,
            };
            replace_ops.push(Operation {
                mod_index: index,
                replace_index,
                target: replace.target.clone(),
                what,
                change: source.unwrap_or(Change::Replace(piece)),
                keep_pack_variants: replace.keep_pack_variants,
                language,
                speaker: None,
                release: replace.release,
                alias: None,
            });
        }
        for (add_index, add) in manifest.adds.iter().enumerate() {
            let Addition::File {
                file,
                language,
                speaker,
                animations,
                battle,
                alias,
            } = &add.addition;
            let piece = read_piece(package, file);
            hash_piece(&mut hasher, file, &piece);
            // A script source is compiled now (it needs nothing from the
            // disc); a message text needs the disc's own container, which a
            // new member does not have yet.
            let piece = piece.and_then(|piece| match sources::kind_of(file) {
                None => Ok(piece),
                Some(SourceKind::Script) => {
                    let text = source_text(&piece, file)?;
                    sources::compile_script(&text)
                        .map(|bytes| Piece::Bytes(bytes.into()))
                        .map_err(|error| format!("`{file}`: {error}"))
                }
                Some(SourceKind::Messages) => Err(format!(
                    "`{file}` is a message text, which is compiled onto the disc's own \
                     container: add the new container as a binary piece, then [[replace]] its \
                     text"
                )),
                Some(SourceKind::Items) => Err(
                    "an items.toml is named by the top-level `items` key, not an [[add]]"
                        .to_owned(),
                ),
            });
            let outcome = parse_target(&add.target).and_then(|what| {
                if !is_addable(&what) {
                    return Err(
                        "an [[add]] names something new: a sound clip (sound:<kind>/<alias>), an \
                         entity entry (<disc>#<kind>.<number>), an indexed member \
                         (<disc>@<member>), a slot below a member (186@<event>/<script>) or an \
                         added equipment model (equipment:<number>)"
                            .to_owned(),
                    );
                }
                // An EVD script is only ever member 0 of a script's inner
                // Kods.
                if sources::kind_of(file) == Some(SourceKind::Script)
                    && !matches!(
                        &what,
                        ModTarget::Disc(target)
                            if target.steps().ends_with(&[Step::Decompress(0), Step::Internal(0)])
                    )
                {
                    return Err(format!(
                        "`{file}` is an event script, which is member 0 of a script's inner Kods: \
                         target 186@<event>/<script>~0/0"
                    ));
                }
                let language = operation_language(&what, *language)?;
                Ok((what, language, piece?))
            });
            match outcome {
                Ok((what, language, piece)) => add_ops.push(Operation {
                    mod_index: index,
                    replace_index: add_index,
                    target: add.target.clone(),
                    change: match &what {
                        ModTarget::Disc(Target::Vfs(Address {
                            region: Some((0, _)),
                            steps,
                            ..
                        })) if steps.is_empty() => Change::AddModel {
                            piece,
                            from: animations.unwrap_or(1),
                            battle: *battle,
                        },
                        _ => Change::Add(piece),
                    },
                    what,
                    keep_pack_variants: false,
                    language,
                    speaker: speaker.clone(),
                    release: None,
                    alias: *alias,
                }),
                Err(reason) => skipped.push(Skipped {
                    mod_index: Some(index),
                    target: Some(add.target.clone()),
                    reason,
                }),
            }
        }
        // `items`: compiled now into whole records (and names), applied to the
        // tables at load.
        let mut item_ops: Vec<Operation> = Vec::new();
        if let Some(file) = &manifest.items {
            let piece = read_piece(package, file);
            hash_piece(&mut hasher, file, &piece);
            let parsed = piece.and_then(|piece| {
                let text = source_text(&piece, file)?;
                sources::parse_items(&text).map_err(|error| format!("`{file}`: {error}"))
            });
            match parsed {
                Ok(items) if items.is_empty() => {}
                Ok(items) => {
                    let items = Arc::new(items);
                    let tables = [
                        (lycoris_formats::item_parameters::ITEM_PARAMETER_DISK, false),
                        (lycoris_formats::item_names::ITEM_NAME_DISK, true),
                    ];
                    for (disk, names) in tables {
                        if names && !items.has_names() {
                            continue;
                        }
                        item_ops.push(Operation {
                            mod_index: index,
                            replace_index: 0,
                            target: format!("items ({file}, disc file {disk})"),
                            what: ModTarget::Disc(Target::Vfs(Address {
                                disk: lycoris_core::DiskIndex(disk),
                                region: None,
                                steps: Vec::new(),
                            })),
                            change: Change::Items {
                                items: Arc::clone(&items),
                                names,
                            },
                            keep_pack_variants: false,
                            language: None,
                            speaker: None,
                            release: None,
                            alias: None,
                        });
                    }
                }
                Err(reason) => skipped.push(Skipped {
                    mod_index: Some(index),
                    target: Some(format!("items ({file})")),
                    reason,
                }),
            }
        }
        // Application order inside the mod: replacements, then additions
        // (entries before the models that keep them, as Jack's model 45 keeps
        // the field set added for it), then replacements inside what the mod
        // adds (a new script's text after the script), then `items`, then
        // patches.
        add_ops.sort_by_key(|op| matches!(op.change, Change::AddModel { .. }));
        let (late, early): (Vec<Operation>, Vec<Operation>) = replace_ops
            .into_iter()
            .partition(|op| add_ops.iter().any(|add| creates(add, &op.what)));
        for op in early.into_iter().chain(add_ops).chain(late).chain(item_ops) {
            push_operation(&mut operations, &mut clashes, &mut overlaps, op);
        }
        for (patch_index, patch) in manifest.patches.iter().enumerate() {
            let what = parse_target(&patch.target).and_then(|what| {
                if matches!(what, ModTarget::Item(_)) {
                    Ok(what)
                } else {
                    Err("a field patch names an item record (item:<number>)".to_owned())
                }
            });
            let change: Result<Change, String> = Ok(Change::Patch(patch.edit.clone()));
            match what.and_then(|what| change.map(|change| (what, change))) {
                Ok((what, change)) => push_operation(
                    &mut operations,
                    &mut clashes,
                    &mut overlaps,
                    Operation {
                        mod_index: index,
                        replace_index: patch_index,
                        target: patch.target.clone(),
                        what,
                        change,
                        keep_pack_variants: false,
                        language: None,
                        speaker: None,
                        release: None,
                        alias: None,
                    },
                ),
                Err(reason) => skipped.push(Skipped {
                    mod_index: Some(index),
                    target: Some(patch.target.clone()),
                    reason,
                }),
            }
        }
        mods[index].content_hash = Some(hasher.finish());
    }

    let mut digest = Digest::new();
    digest.update(b"lycoris-mods-fingerprint-v1");
    for m in mods.iter().filter(|m| m.active) {
        digest.update(&(m.id.len() as u64).to_le_bytes());
        digest.update(m.id.as_bytes());
        digest.update(&(m.version.len() as u64).to_le_bytes());
        digest.update(m.version.as_bytes());
        digest.update(&m.content_hash.unwrap_or_default());
    }
    Resolution {
        mods,
        operations,
        clashes,
        overlaps,
        skipped,
        fingerprint: digest.finish(),
    }
}

/// Add `op` after the operations so far: an earlier operation it clashes with
/// is dropped (the later mod wins), and replacements where one holds the
/// other are noted as overlaps (both apply, in order).
fn push_operation(
    operations: &mut Vec<Operation>,
    clashes: &mut Vec<Clash>,
    overlaps: &mut Vec<Overlap>,
    op: Operation,
) {
    if let Some(at) = operations
        .iter()
        .position(|earlier| earlier.clashes_with(&op))
    {
        let lost = operations.remove(at);
        clashes.push(Clash {
            winner: op.mod_index,
            winner_target: op.target.clone(),
            loser: lost.mod_index,
            loser_target: lost.target,
        });
    }
    if op.change.replaces() {
        // Pieces for different releases never apply on the same disc.
        for earlier in operations.iter().filter(|earlier| {
            earlier.change.replaces()
                && !matches!((earlier.release, op.release), (Some(a), Some(b)) if a != b)
        }) {
            let later_is_parent = target_holds(&op.what, &earlier.what);
            if later_is_parent || target_holds(&earlier.what, &op.what) {
                overlaps.push(Overlap {
                    earlier: earlier.mod_index,
                    earlier_target: earlier.target.clone(),
                    later: op.mod_index,
                    later_target: op.target.clone(),
                    later_is_parent,
                });
            }
        }
    }
    operations.push(op);
}

/// A `[[replace]]`'s piece: read in place for a whole-file target when the
/// package can serve it so, otherwise held.
pub(crate) fn load_piece(
    package: &ModPackage,
    what: Option<&ModTarget>,
    file: &str,
) -> Result<Piece, String> {
    match what {
        Some(what) if is_whole_file(what) => stream_piece(package, file),
        _ => read_piece(package, file),
    }
}

/// Add a piece to a content hash: its bytes, its stamp when read in place,
/// or "missing".
pub(crate) fn hash_piece(hasher: &mut ContentHasher, file: &str, piece: &Result<Piece, String>) {
    match piece {
        Ok(Piece::Bytes(data)) => hasher.file(file, Some(data)),
        Ok(Piece::Stream(streamed)) => hasher.stamp(file, streamed.stamp()),
        Err(_) => hasher.file(file, None),
    }
}

/// [`parse_target`] for the package's own content hash.
pub(crate) fn target_of(target: &str) -> Option<ModTarget> {
    parse_target(target).ok()
}

/// A source file's text: UTF-8, read whole.
fn source_text(piece: &Piece, file: &str) -> Result<Arc<str>, String> {
    let bytes = piece
        .bytes()
        .map_err(|error| format!("the file `{file}` cannot be read: {error}"))?;
    std::str::from_utf8(&bytes)
        .map(Arc::from)
        .map_err(|_| format!("`{file}` is a source but not UTF-8 text"))
}

pub(crate) fn read_piece(package: &ModPackage, file: &str) -> Result<Piece, String> {
    match package.read(file) {
        Ok(data) => Ok(Piece::Bytes(data.into())),
        Err(e) => Err(piece_error(file, &e)),
    }
}

/// The piece read in place when the package can serve it so, else held.
fn stream_piece(package: &ModPackage, file: &str) -> Result<Piece, String> {
    match package.stream(file) {
        Ok(Some(streamed)) => Ok(Piece::Stream(Arc::new(streamed))),
        Ok(None) => read_piece(package, file),
        Err(e) => Err(piece_error(file, &e)),
    }
}

fn piece_error(file: &str, error: &io::Error) -> String {
    if error.kind() == io::ErrorKind::NotFound {
        format!("the file `{file}` is not in the mod")
    } else {
        format!("the file `{file}` cannot be read: {error}")
    }
}
