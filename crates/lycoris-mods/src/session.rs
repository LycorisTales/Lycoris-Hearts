//! What the game calls: find, resolve and build the mod set for a game load,
//! and the plain report the Settings → Mods page and the log show.
use crate::sources::SourceKind;
use crate::{
    disc::{
        DiscChange, DiscOperation, Edit, ModLayer, ModLog, ModdedDisc, OtherDiscs, VoiceLanguageOf,
        VoiceOperation,
    },
    discover, edits,
    manifest::{Language, Release},
    resolve::{self, Builtin, Change, ModTarget},
};
use lycoris_core::GameBuild;
use lycoris_formats::{message_text::GlyphCodec, source::open_base_source};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

/// The `mods` folder inside the player's documents folder
/// (`config::documents_dir()` in the app).
pub fn mods_dir(documents_dir: &Path) -> PathBuf {
    documents_dir.join("mods")
}

/// The file listing the mods switched on in Settings → Mods, one mod key
/// per line, inside the app's config folder. A mod not listed is off, so a
/// newly added mod starts off until the player switches it on.
pub fn enabled_path(config_dir: &Path) -> PathBuf {
    config_dir.join("mods-enabled.txt")
}

/// The switched-on mod keys. A missing or unreadable file is an empty set.
pub fn read_enabled(path: &Path) -> BTreeSet<String> {
    std::fs::read_to_string(path)
        .map(|text| {
            text.lines()
                .map(str::trim)
                .filter(|line| !line.is_empty() && !line.starts_with('#'))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Write the switched-on mod keys (through a temporary file, so a crash
/// leaves the old list).
pub fn write_enabled(path: &Path, enabled: &BTreeSet<String>) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension("txt.tmp");
    {
        let mut file = std::fs::File::create(&temporary)?;
        writeln!(
            file,
            "# Mods switched on in Settings -> Mods, one mod id per line."
        )?;
        for key in enabled {
            writeln!(file, "{key}")?;
        }
        file.sync_all()?;
    }
    std::fs::rename(&temporary, path)
}

/// Switch one mod on or off in the list at `path`.
pub fn set_enabled(path: &Path, key: &str, enabled: bool) -> io::Result<()> {
    let mut list = read_enabled(path);
    if enabled {
        list.insert(key.to_owned());
    } else {
        list.remove(key);
    }
    write_enabled(path, &list)
}

/// The key the on/off list uses for a found mod: its `id`, or its file name
/// when its `mod.toml` could not be read.
pub fn mod_key(found: &discover::FoundMod) -> String {
    match &found.manifest {
        Ok(manifest) => manifest.id.clone(),
        Err(_) => found.file_name.clone(),
    }
}

/// One mod as the Settings → Mods page lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModEntry {
    /// The key the on/off list uses: the mod's `id`, or its file name when
    /// its `mod.toml` could not be read.
    pub key: String,
    /// The folder or `.zip` name, which sets the order.
    pub file_name: String,
    pub name: String,
    pub version: String,
    pub author: Option<String>,
    pub description: Option<String>,
    /// The player's switch.
    pub enabled: bool,
    /// Save slots do not record the mod (`save_safe` in `mod.toml`).
    pub save_safe: bool,
    pub state: ModState,
}

/// What happened to a mod at the last game load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModState {
    /// Applied; `pieces` of its replacements took effect.
    Applied { pieces: usize },
    /// Switched off by the player.
    Disabled,
    /// Not applied, with the reason (unreadable package, bad `mod.toml`,
    /// missing requirement, duplicate id, …).
    Skipped(String),
}

/// What the last game load did with the mods, for the Settings → Mods page,
/// the log and saved states.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModsReport {
    pub mods_dir: PathBuf,
    /// Every mod found, in the order they apply.
    pub mods: Vec<ModEntry>,
    /// Two mods replacing the same thing: which won (one line each).
    pub clashes: Vec<String>,
    /// Pieces that could not apply, and why (one line each).
    pub problems: Vec<String>,
    /// Other things worth knowing: packed copies overwritten or kept,
    /// overlapping replacements (one line each).
    pub notes: Vec<String>,
    /// Mods were not looked at: `--no-mods`, or a verification or capture run.
    pub turned_off: bool,
    /// The active mod set's fingerprint, when any replacement applied.
    pub fingerprint: Option<[u8; 32]>,
    /// Port features the active mods switch on (`features` in `mod.toml`).
    pub features: BTreeSet<String>,
    /// Feature settings the active mods give (`[global-friend-exp]` with
    /// `percent = 50`): feature -> key -> number. A later mod's value wins.
    pub settings: BTreeMap<String, BTreeMap<String, i64>>,
}

impl ModsReport {
    /// The number an active mod sets for `key` of feature `feature`.
    pub fn setting(&self, feature: &str, key: &str) -> Option<i64> {
        self.settings.get(feature)?.get(key).copied()
    }

    /// `(key, version)` of every applied mod, in order: what a saved state
    /// records.
    pub fn active_mods(&self) -> Vec<(String, String)> {
        self.mods
            .iter()
            .filter(|entry| matches!(entry.state, ModState::Applied { .. }))
            .map(|entry| (entry.key.clone(), entry.version.clone()))
            .collect()
    }

    /// `(key, version)` of every applied mod that is not save-safe, in order:
    /// what a save-slot sidecar records.
    pub fn save_slot_mods(&self) -> Vec<(String, String)> {
        self.mods
            .iter()
            .filter(|entry| matches!(entry.state, ModState::Applied { .. }) && !entry.save_safe)
            .map(|entry| (entry.key.clone(), entry.version.clone()))
            .collect()
    }

    /// Keys of the mods found, on or off, that are save-safe.
    pub fn save_safe_keys(&self) -> BTreeSet<String> {
        self.mods
            .iter()
            .filter(|entry| entry.save_safe)
            .map(|entry| entry.key.clone())
            .collect()
    }

    /// Lines for the log.
    pub fn summary(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if self.turned_off {
            lines.push("mods: off for this launch".to_owned());
            return lines;
        }
        lines.push(format!(
            "mods: {} found in {}",
            self.mods.len(),
            self.mods_dir.display()
        ));
        for entry in &self.mods {
            let state = match &entry.state {
                ModState::Applied { pieces } => format!("applied ({pieces} pieces)"),
                ModState::Disabled => "switched off".to_owned(),
                ModState::Skipped(reason) => format!("skipped: {reason}"),
            };
            lines.push(format!(
                "mods: {} ({} {}): {state}",
                entry.file_name, entry.key, entry.version
            ));
        }
        lines.extend(
            self.clashes
                .iter()
                .map(|line| format!("mods: clash: {line}")),
        );
        lines.extend(
            self.problems
                .iter()
                .map(|line| format!("mods: problem: {line}")),
        );
        lines.extend(self.notes.iter().map(|line| format!("mods: note: {line}")));
        if !self.features.is_empty() {
            lines.push(format!(
                "mods: features on: {}",
                self.features.iter().cloned().collect::<Vec<_>>().join(", ")
            ));
        }
        for (feature, values) in &self.settings {
            let values: Vec<String> = values
                .iter()
                .map(|(key, value)| format!("{key} = {value}"))
                .collect();
            lines.push(format!(
                "mods: feature settings: [{feature}] {}",
                values.join(", ")
            ));
        }
        lines
    }
}

/// The result of preparing mods for one game load.
pub struct LoadedMods {
    /// Install with `lycoris_formats::source::install_layer` when present.
    pub layer: Option<Arc<ModLayer>>,
    pub report: ModsReport,
    /// `builtin/boot/enix-logo`: the PNG to draw as the boot logo.
    pub logo_png: Option<Arc<[u8]>>,
    /// `builtin/ui/settings-text`: `section.key` to text, merged in mod order.
    pub settings_text: BTreeMap<String, String>,
    /// `builtin/kh2/sounds`: the sound clips of feature `kh2-combo`.
    pub kh2_sounds: Option<Arc<[u8]>>,
    /// `builtin/kh2/effects`: the effect table of feature `kh2-combo`.
    pub kh2_effects: Option<Arc<[u8]>>,
    /// `builtin/kh2/command-menu`: the battle command menu's art of feature
    /// `kh2-combo`.
    pub kh2_command_menu: Option<Arc<[u8]>>,
    /// New story lines' speakers (`[[add]]` of a kind-3 clip with
    /// `speaker`), by alias: for `voice_cast::set_mod_story_speakers`. Only
    /// aliases the game disc does not have.
    pub story_speakers: BTreeMap<u32, String>,
}

/// What the game tells the loader about voice discs.
#[derive(Clone)]
pub struct VoiceDiscs {
    /// A disc's voice language (English or Japanese) from its base data:
    /// the loaded game gets the clips for its language, and any other disc
    /// opened through `open_source` the clips for its own.
    pub language_of: VoiceLanguageOf,
    /// Where problems found after the load (another disc's clips) go.
    pub log: ModLog,
}

impl VoiceDiscs {
    /// No disc's voice language is known (only clips tagged `both` apply);
    /// lines go to standard error.
    pub fn unknown() -> Self {
        Self {
            language_of: Arc::new(|_| None),
            log: Arc::new(|line| eprintln!("{line}")),
        }
    }
}

/// A report for a launch that does not look at mods.
pub fn turned_off(mods_dir: &Path) -> LoadedMods {
    LoadedMods {
        layer: None,
        report: ModsReport {
            mods_dir: mods_dir.to_path_buf(),
            turned_off: true,
            ..ModsReport::default()
        },
        logo_png: None,
        settings_text: BTreeMap::new(),
        kh2_sounds: None,
        kh2_effects: None,
        kh2_command_menu: None,
        story_speakers: BTreeMap::new(),
    }
}

/// `section.key` to text from a `settings_text.toml`-shaped file.
fn parse_settings_text(bytes: &[u8]) -> Result<BTreeMap<String, String>, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "the file is not UTF-8 text".to_owned())?;
    let document: toml_edit::DocumentMut = text
        .parse()
        .map_err(|error| format!("not valid TOML ({error})"))?;
    let mut lines = BTreeMap::new();
    for (section, item) in document.iter() {
        let entries = item
            .as_table_like()
            .ok_or_else(|| format!("`{section}` is not a [section]"))?;
        for (key, value) in entries.iter() {
            let text = value
                .as_str()
                .ok_or_else(|| format!("`{section}.{key}` is not text in quotes"))?;
            lines.insert(format!("{section}.{key}"), text.to_owned());
        }
    }
    Ok(lines)
}

/// One plain name, stored as a zero-padded personal record in the disc font.
fn parse_form_name(bytes: &[u8], text: Option<&edits::TextContext>) -> Result<[u8; 32], String> {
    let text = text.ok_or("the disc's character table is unavailable")?;
    let name = std::str::from_utf8(bytes).map_err(|_| "the name is not UTF-8 text")?;
    let name = name.strip_prefix('\u{feff}').unwrap_or(name);
    let name = name
        .strip_suffix("\r\n")
        .or_else(|| name.strip_suffix('\n'))
        .unwrap_or(name);
    if name.trim().is_empty() || name.chars().any(char::is_control) || name.contains(['{', '}']) {
        return Err("expected one nonempty name without control characters or tags".to_owned());
    }
    let limit = if text.build == GameBuild::Japan {
        8
    } else {
        16
    };
    if name.chars().count() > limit {
        return Err(format!(
            "a name holds at most {limit} glyphs on this release"
        ));
    }
    let mut encoded = [0; 32];
    for (slot, character) in encoded.as_chunks_mut::<2>().0.iter_mut().zip(name.chars()) {
        let word = if character == ' ' {
            lycoris_formats::item_names::SPACE_WORD
        } else {
            text.codec
                .word(character)
                .ok_or_else(|| format!("the disc's font has no glyph for `{character}`"))?
        };
        *slot = word.to_le_bytes();
    }
    Ok(encoded)
}

/// Find, resolve and build the mods in `mods_dir` for the game at
/// `game_path`, applying only the mods whose keys are in `enabled` (every
/// other mod is off). Never fails: problems are in the report and the rest
/// applies. `limit` bounds each disc read.
///
/// The game disc gets every disc replacement except sound clips tagged for
/// the other voice language; those wait in the layer for a disc that speaks
/// it ([`VoiceDiscs`]).
pub fn load(
    game_path: &Path,
    mods_dir: &Path,
    enabled: &BTreeSet<String>,
    voices: &VoiceDiscs,
    limit: usize,
) -> LoadedMods {
    load_discovered(
        game_path,
        mods_dir,
        enabled,
        voices,
        limit,
        discover::discover(mods_dir),
    )
}

/// Resolve the packages accepted by the host's discovery policy.
pub fn load_discovered(
    game_path: &Path,
    mods_dir: &Path,
    enabled: &BTreeSet<String>,
    voices: &VoiceDiscs,
    limit: usize,
    found: Vec<discover::FoundMod>,
) -> LoadedMods {
    let disabled: BTreeSet<String> = found
        .iter()
        .map(mod_key)
        .filter(|key| !enabled.contains(key))
        .collect();
    // The disc's build, read once and only when something needs it: a mod
    // or a piece for one release, or sources compiled for the disc's text.
    let identity: std::cell::OnceCell<Option<GameBuild>> = std::cell::OnceCell::new();
    let disc_build = || {
        *identity.get_or_init(|| {
            open_base_source(game_path, limit as u64)
                .ok()
                .and_then(|base| lycoris_formats::build::identify(base.as_ref()).ok())
                .map(|identity| identity.build)
        })
    };
    let mod_level_release = found.iter().any(|entry| {
        entry
            .manifest
            .as_ref()
            .is_ok_and(|manifest| manifest.release.is_some())
    });
    let resolution = if mod_level_release {
        resolve::resolve_for_release(found, &disabled, disc_build().and_then(Release::of))
    } else {
        resolve::resolve(found, &disabled)
    };
    let file = |index: usize| {
        resolution
            .mods
            .get(index)
            .map_or_else(String::new, |status| status.file_name.clone())
    };
    let mut report = ModsReport {
        mods_dir: mods_dir.to_path_buf(),
        ..ModsReport::default()
    };
    for clash in &resolution.clashes {
        report.clashes.push(format!(
            "{}: {} wins over {}",
            clash.winner_target,
            file(clash.winner),
            file(clash.loser)
        ));
    }
    for overlap in &resolution.overlaps {
        report.notes.push(format!(
            "{} ({}) applies after {} ({}){}",
            file(overlap.later),
            overlap.later_target,
            file(overlap.earlier),
            overlap.earlier_target,
            if overlap.later_is_parent {
                " and replaces it"
            } else {
                ""
            }
        ));
    }
    for skipped in &resolution.skipped {
        let owner = skipped.mod_index.map_or_else(String::new, file);
        report.problems.push(match &skipped.target {
            Some(target) => format!("{owner}: {target}: {}", skipped.reason),
            None => format!("{owner}: {}", skipped.reason),
        });
    }
    let mut applied = vec![0usize; resolution.mods.len()];
    let mut attempted = vec![0usize; resolution.mods.len()];
    let mut count = |index: usize, ok: bool| {
        if let Some(value) = attempted.get_mut(index) {
            *value += 1;
        }
        if ok && let Some(value) = applied.get_mut(index) {
            *value += 1;
        }
    };

    // Pieces for one release (`release`) apply only on that disc.
    let disc_release = if resolution
        .operations
        .iter()
        .any(|operation| operation.release.is_some())
    {
        disc_build().and_then(Release::of)
    } else {
        None
    };
    let for_this_disc = |operation: &resolve::Operation| {
        operation
            .release
            .is_none_or(|release| Some(release) == disc_release)
    };
    let other_release = resolution
        .operations
        .iter()
        .filter(|operation| !for_this_disc(operation))
        .count();
    if other_release > 0 {
        report.notes.push(format!(
            "{other_release} pieces are for another release and are not used on this disc"
        ));
    }

    // Built-in resources.
    let mut logo_png = None;
    let mut kh2_sounds = None;
    let mut kh2_effects = None;
    let mut kh2_command_menu = None;
    let mut settings_text: BTreeMap<String, String> = BTreeMap::new();
    let mut text_owner: BTreeMap<String, usize> = BTreeMap::new();
    let mut form_names = Vec::new();
    for operation in &resolution.operations {
        if !for_this_disc(operation) {
            continue;
        }
        let ModTarget::Builtin(builtin) = operation.what else {
            continue;
        };
        let owner = file(operation.mod_index);
        let outcome = operation
            .piece()
            .ok_or_else(|| "a built-in target takes a [[replace]]".to_owned())
            .and_then(|piece| piece.bytes().map_err(|error| error.to_string()));
        let outcome = match builtin {
            Builtin::PersonFormName(form) => {
                // Compile these with the other text using the same disc codec.
                form_names.push((form, operation, outcome));
                continue;
            }
            Builtin::EnixLogo => outcome.map(|png| {
                logo_png = Some(png);
            }),
            Builtin::Kh2Sounds => outcome.map(|bytes| {
                kh2_sounds = Some(bytes);
            }),
            Builtin::Kh2Effects => outcome.map(|bytes| {
                kh2_effects = Some(bytes);
            }),
            Builtin::Kh2CommandMenu => outcome.map(|bytes| {
                kh2_command_menu = Some(bytes);
            }),
            Builtin::SettingsText => {
                outcome
                    .and_then(|bytes| parse_settings_text(&bytes))
                    .map(|lines| {
                        for (key, text) in lines {
                            if let Some(&earlier) = text_owner.get(&key)
                                && earlier != operation.mod_index
                            {
                                report.clashes.push(format!(
                                    "{}: {key}: {owner} wins over {}",
                                    operation.target,
                                    file(earlier)
                                ));
                            }
                            text_owner.insert(key.clone(), operation.mod_index);
                            settings_text.insert(key, text);
                        }
                    })
            }
        };
        if let Err(error) = &outcome {
            report
                .problems
                .push(format!("{owner}: {}: {error}", operation.target));
        }
        count(operation.mod_index, outcome.is_ok());
    }

    // Disc replacements: the game disc's now, other voice discs' later.
    let main_language = if resolution.operations.is_empty() {
        None
    } else {
        open_base_source(game_path, limit as u64)
            .ok()
            .and_then(|base| (voices.language_of)(base.as_ref()))
    };
    let mut main = Vec::new();
    let mut voice_operations = Vec::new();
    let mut equipment = Vec::new();
    for operation in &resolution.operations {
        if !for_this_disc(operation) {
            continue;
        }
        let target = match &operation.what {
            ModTarget::Disc(target) => target,
            ModTarget::Item(_) => {
                main.push(operation);
                continue;
            }
            ModTarget::Equipment(_) => {
                equipment.push(operation);
                continue;
            }
            ModTarget::Builtin(_) => continue,
        };
        match operation.language {
            None => main.push(operation),
            Some(language) => {
                if main_language.is_some_and(|disc| language.covers(disc))
                    || (main_language.is_none() && language == Language::Both)
                {
                    main.push(operation);
                }
                if let Some(piece) = operation.piece() {
                    voice_operations.push(VoiceOperation {
                        target: target.clone(),
                        piece: piece.clone(),
                        add: matches!(operation.change, Change::Add(_)),
                        language,
                        label: format!("{}: {}", file(operation.mod_index), operation.target),
                    });
                }
            }
        }
    }
    let mut layer = None;
    if !main.is_empty()
        || !voice_operations.is_empty()
        || !equipment.is_empty()
        || !form_names.is_empty()
    {
        match open_base_source(game_path, limit as u64) {
            Ok(base) => {
                let needs_text = !form_names.is_empty()
                    || main.iter().any(|operation| {
                        matches!(
                            &operation.change,
                            Change::Source {
                                kind: SourceKind::Messages,
                                ..
                            } | Change::Items { names: true, .. }
                        )
                    });
                let text = if needs_text {
                    match disc_build() {
                        Some(build) => match GlyphCodec::load(base.as_ref(), build) {
                            Ok(codec) => Some(Arc::new(edits::TextContext { build, codec })),
                            Err(error) => {
                                report.problems.push(format!(
                                    "the disc's glyph table could not be read, so message texts \
                                     and names do not compile: {error}"
                                ));
                                None
                            }
                        },
                        None => None,
                    }
                } else {
                    None
                };
                // Item patches and sources become edits of what they name.
                let edits: Vec<Option<(lycoris_formats::rebuild::Target, Box<Edit>)>> = main
                    .iter()
                    .map(|operation| edits::edit_for(operation, text.as_ref()))
                    .collect();
                let operations: Vec<DiscOperation<'_>> = main
                    .iter()
                    .zip(&edits)
                    .filter_map(|(operation, edit)| {
                        match (edit, &operation.what, &operation.change) {
                            (Some((target, edit)), _, _) => Some(DiscOperation {
                                target,
                                change: DiscChange::Edit(edit.as_ref()),
                                keep_pack_variants: false,
                            }),
                            (None, ModTarget::Disc(target), Change::Replace(piece)) => {
                                Some(DiscOperation {
                                    target,
                                    change: DiscChange::Replace(piece),
                                    keep_pack_variants: operation.keep_pack_variants,
                                })
                            }
                            (
                                None,
                                ModTarget::Disc(target),
                                Change::AddModel {
                                    piece,
                                    from,
                                    battle,
                                },
                            ) => Some(DiscOperation {
                                target,
                                change: DiscChange::AddModel {
                                    piece,
                                    from: *from as usize,
                                    battle: *battle,
                                },
                                keep_pack_variants: false,
                            }),
                            (None, ModTarget::Disc(target), Change::Add(piece)) => {
                                Some(DiscOperation {
                                    target,
                                    change: DiscChange::Add {
                                        piece,
                                        alias: operation.alias,
                                    },
                                    keep_pack_variants: false,
                                })
                            }
                            _ => None,
                        }
                    })
                    .collect();
                let (mut disc, build) =
                    ModdedDisc::build(base.as_ref(), &operations, resolution.fingerprint, limit);
                // Added equipment models are files of their own.
                for operation in &equipment {
                    let ModTarget::Equipment(number) = operation.what else {
                        continue;
                    };
                    let outcome = operation
                        .piece()
                        .ok_or_else(|| "an added equipment model takes an [[add]]".to_owned())
                        .and_then(|piece| piece.bytes().map_err(|error| error.to_string()))
                        .and_then(|bytes| {
                            let disk = lycoris_formats::datacenter::added_equipment_disk(number)
                                .ok_or_else(|| "outside the added equipment numbers".to_owned())?;
                            disc.add_file(disk, bytes);
                            Ok(())
                        });
                    count(operation.mod_index, outcome.is_ok());
                    if let Err(error) = outcome {
                        report.problems.push(format!(
                            "{}: {}: {error}",
                            file(operation.mod_index),
                            operation.target
                        ));
                    }
                }
                let mut form_owner = BTreeMap::new();
                for (form, operation, bytes) in form_names {
                    let index = operation.mod_index;
                    let outcome = bytes.and_then(|bytes| parse_form_name(&bytes, text.as_deref()));
                    count(index, outcome.is_ok());
                    match outcome {
                        Ok(name) => {
                            if let Some(earlier) = form_owner.insert(form, index)
                                && earlier != index
                            {
                                report.clashes.push(format!(
                                    "{}: {} wins over {}",
                                    operation.target,
                                    file(index),
                                    file(earlier)
                                ));
                            }
                            disc.person_form_names.insert(form, name);
                        }
                        Err(error) => report.problems.push(format!(
                            "{}: {}: {error}",
                            file(index),
                            operation.target
                        )),
                    }
                }
                for (operation, outcome) in main.iter().zip(build.outcomes) {
                    let owner = file(operation.mod_index);
                    count(operation.mod_index, outcome.is_ok());
                    match outcome {
                        Ok(notes) => report.notes.extend(
                            notes
                                .into_iter()
                                .map(|note| format!("{owner}: {}: {note}", operation.target)),
                        ),
                        Err(error) => report
                            .problems
                            .push(format!("{owner}: {}: {error}", operation.target)),
                    }
                }
                if !disc.is_empty() || !voice_operations.is_empty() {
                    layer = Some(Arc::new(
                        ModLayer::new(game_path, Arc::new(disc)).with_other_discs(OtherDiscs {
                            operations: voice_operations,
                            voice_language: Arc::clone(&voices.language_of),
                            log: Arc::clone(&voices.log),
                            fingerprint: resolution.fingerprint,
                            limit,
                        }),
                    ));
                }
            }
            Err(error) => report.problems.push(format!(
                "the game disc could not be opened for mods: {error}"
            )),
        }
    }
    // Features and their settings of the mods that are part of the set; a
    // later mod's setting wins.
    for status in resolution.mods.iter().filter(|status| status.active) {
        report.features.extend(status.features.iter().cloned());
        for (feature, values) in &status.settings {
            report
                .settings
                .entry(feature.clone())
                .or_default()
                .extend(values.iter().map(|(key, value)| (key.clone(), *value)));
        }
    }
    if layer.is_some()
        || logo_png.is_some()
        || kh2_sounds.is_some()
        || kh2_effects.is_some()
        || kh2_command_menu.is_some()
        || !settings_text.is_empty()
        || !report.features.is_empty()
        || !report.settings.is_empty()
    {
        report.fingerprint = Some(resolution.fingerprint);
    }
    for (index, status) in resolution.mods.iter().enumerate() {
        let state = if !status.enabled {
            ModState::Disabled
        } else if !status.active {
            ModState::Skipped(
                status
                    .reason
                    .clone()
                    .unwrap_or_else(|| "not applied".to_owned()),
            )
        } else if attempted[index] > 0 && applied[index] == 0 {
            ModState::Skipped("none of its pieces could apply".to_owned())
        } else {
            // Still part of the mod set (and its fingerprint) when a later mod
            // replaced every piece it has; say so.
            if attempted[index] == 0 && resolution.clashes.iter().any(|clash| clash.loser == index)
            {
                report.notes.push(format!(
                    "{}: every piece is replaced by a later mod",
                    status.file_name
                ));
            }
            ModState::Applied {
                pieces: applied[index],
            }
        };
        report.mods.push(ModEntry {
            key: status.id.clone(),
            file_name: status.file_name.clone(),
            name: status.name.clone(),
            version: status.version.clone(),
            author: status.author.clone(),
            description: status.description.clone(),
            enabled: status.enabled,
            save_safe: status.save_safe,
            state,
        });
    }
    // Speakers of new story lines: only for kind 3, and only for aliases the
    // base disc does not have (shipped lines keep their cast row).
    let mut story_speakers = BTreeMap::new();
    let mut shipped: Option<Option<Vec<u32>>> = None;
    for operation in &resolution.operations {
        let (Change::Add(_), Some(speaker)) = (&operation.change, &operation.speaker) else {
            continue;
        };
        let owner = file(operation.mod_index);
        let ModTarget::Disc(lycoris_formats::rebuild::Target::Sound { kind, alias }) =
            operation.what
        else {
            continue;
        };
        if kind != 3 {
            report.notes.push(format!(
                "{owner}: {}: `speaker` is only used for story lines (kind 3); kind {kind} clips \
                 name their character in the alias",
                operation.target
            ));
            continue;
        }
        let aliases = shipped.get_or_insert_with(|| story_aliases(game_path, limit));
        if aliases
            .as_ref()
            .is_some_and(|aliases| aliases.binary_search(&alias).is_ok())
        {
            report.notes.push(format!(
                "{owner}: {}: the disc already has this story line; `speaker` is not used",
                operation.target
            ));
            continue;
        }
        story_speakers.insert(alias, speaker.clone());
    }
    LoadedMods {
        layer,
        report,
        logo_png,
        settings_text,
        kh2_sounds,
        kh2_effects,
        kh2_command_menu,
        story_speakers,
    }
}

/// The game disc's own story-line aliases (sound kind 3), sorted; `None` when
/// they cannot be read.
fn story_aliases(game_path: &Path, limit: usize) -> Option<Vec<u32>> {
    use lycoris_formats::seqw::{SOUND_KINDS, SoundIndex};
    let base = open_base_source(game_path, limit as u64).ok()?;
    let index = SoundIndex::load(base.as_ref(), 8 << 20).ok()?;
    let kind = SOUND_KINDS.iter().find(|kind| kind.kind == 3)?;
    let table = index.table(kind).ok()?;
    let mut aliases: Vec<u32> = (0..table.len())
        .filter_map(|slot| table.alias(slot).ok())
        .collect();
    aliases.sort_unstable();
    Some(aliases)
}
