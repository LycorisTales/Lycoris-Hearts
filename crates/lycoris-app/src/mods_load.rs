//! Install the mods layer before game assets open. Save slots embed the active
//! mod list and warn about missing mods on load. Version 1 keeps its list
//! beside the slot and is upgraded on the next save.
use crate::mods_state;
use lycoris_formats::{
    build,
    source::{AssetSource, DEFAULT_READ_LIMIT, SourceLayer, install_layer, installed_layer},
};
use lycoris_mods::{manifest::Language, session};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

/// Resolve the required ZIP and any enabled optional mods.
pub fn load_for_game(game_path: &Path, optional_mods: bool) -> bool {
    let Some(mods_dir) = mods_state::mods_dir() else {
        install_layer(None);
        lycoris_formats::voice_cast::set_mod_story_speakers(Default::default());
        mods_state::set_report(None);
        eprintln!("mods: no documents folder; mods are not loaded");
        return false;
    };
    let loaded = {
        // Created even when empty, so the folder shows in the iOS Files app
        // and Settings' Open Mods Folder has somewhere to go.
        if let Err(error) = std::fs::create_dir_all(&mods_dir) {
            eprintln!(
                "mods: could not create the mods folder {}: {error}",
                mods_dir.display()
            );
        }
        let mut enabled = mods_state::enabled_path()
            .filter(|_| optional_mods)
            .map(|path| session::read_enabled(&path))
            .unwrap_or_default();
        enabled.insert(crate::mods_page::REQUIRED_ID.to_owned());
        let limit = usize::try_from(DEFAULT_READ_LIMIT).unwrap_or(usize::MAX);
        let voices = session::VoiceDiscs {
            language_of: Arc::new(disc_voice_language),
            log: Arc::new(append_log),
        };
        session::load_discovered(
            game_path,
            &mods_dir,
            &enabled,
            &voices,
            limit,
            crate::mods_page::game_packages(&mods_dir),
        )
    };
    let mut report = loaded.report;
    let ready = loaded.layer.is_some()
        && report.features.contains("kh2-combo")
        && report.mods.iter().any(|entry| {
            entry.key == crate::mods_page::REQUIRED_ID
                && matches!(entry.state, session::ModState::Applied { pieces } if pieces > 0)
                && mods_dir.join(&entry.file_name).is_file()
        });
    if !ready {
        write_log(&report.summary());
        mods_state::set_report(Some(report));
        return false;
    }
    // Program text: only lines the settings text already has.
    let mut text = std::collections::HashMap::new();
    let mut kh2_text = std::collections::HashMap::new();
    for (key, line) in loaded.settings_text {
        if let Some(kh2_key) = key.strip_prefix(crate::kh2_text::SECTION) {
            kh2_text.insert(kh2_key.to_owned(), line);
        } else if crate::settings_text::has_key(&key) {
            text.insert(key, line);
        } else {
            report.problems.push(format!(
                "builtin/ui/settings-text: `{key}` is not a line of the port's text"
            ));
        }
    }
    crate::settings_text::set_overrides((!text.is_empty()).then_some(text));
    crate::kh2_text::set(kh2_text);
    // Mod feature `kh2-combo`: Jack's motion sets carry the mod's motions only
    // in his character file, so no map's packed copy may stand in for them.
    lycoris_engine::world::packing_files::set_unpacked_motions(
        report.features.contains("kh2-combo").then_some(1),
    );
    mods_state::set_logo_png(loaded.logo_png);
    // Mod feature `kh2-combo`'s sound clips.
    let kh2_sounds = loaded.kh2_sounds.and_then(
        |bytes| match lycoris_audio::kh2_sounds::Bank::parse(&bytes) {
            Ok(bank) => Some(Arc::new(bank)),
            Err(error) => {
                report.problems.push(format!("builtin/kh2/sounds: {error}"));
                None
            }
        },
    );
    lycoris_audio::kh2_sounds::install(kh2_sounds);
    // Mod feature `kh2-combo`'s effect table (the weapon trail).
    mods_state::set_kh2_effects(loaded.kh2_effects);
    // Mod feature `kh2-combo`'s battle command menu art.
    mods_state::set_kh2_command_menu(loaded.kh2_command_menu);
    // Who speaks new story lines, for Voice Language's per-speaker choices.
    for refusal in lycoris_formats::voice_cast::set_mod_story_speakers(loaded.story_speakers) {
        report.problems.push(refusal.to_string());
    }
    install_layer(
        loaded
            .layer
            .map(|layer| layer as Arc<dyn SourceLayer + 'static>),
    );
    let lines = report.summary();
    for line in &lines {
        eprintln!("{line}");
    }
    write_log(&lines);
    mods_state::set_report(Some(report));
    true
}

/// The voice language of a disc's base data: what `audio_language` reads for
/// Voice Language: English for a USA disc, Japanese for a Japan or UNDUB disc.
fn disc_voice_language(source: &dyn AssetSource) -> Option<Language> {
    let identity = build::identify(source).ok()?;
    match crate::audio_language::voice_language(source, identity.build)? {
        crate::audio_language::AudioLanguage::English => Some(Language::English),
        crate::audio_language::AudioLanguage::Japanese => Some(Language::Japanese),
    }
}

/// Remove the mods layer and the built-in replacements when the game
/// unloads. The report stays for the Settings → Mods page; the next game load
/// resolves the mods again.
pub fn unload() {
    install_layer(None);
    crate::settings_text::set_overrides(None);
    mods_state::set_logo_png(None);
    lycoris_audio::kh2_sounds::install(None);
    mods_state::set_kh2_effects(None);
    mods_state::set_kh2_command_menu(None);
    lycoris_formats::voice_cast::set_mod_story_speakers(Default::default());
}

/// Add a line to `diagnostics/mods.log` (and standard error): what the mods
/// layer finds after the game load, such as the other voice disc's clips.
pub(crate) fn append_log(line: &str) {
    eprintln!("{line}");
    let Some(path) =
        crate::config::config_dir().map(|dir| dir.join("diagnostics").join("mods.log"))
    else {
        return;
    };
    let result = (|| -> io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)?;
        writeln!(file, "{line}")
    })();
    if let Err(error) = result {
        eprintln!("mods: could not write {}: {error}", path.display());
    }
}

/// `config_dir()/diagnostics/mods.log`, rewritten at every game load.
fn write_log(lines: &[String]) {
    let Some(path) =
        crate::config::config_dir().map(|dir| dir.join("diagnostics").join("mods.log"))
    else {
        return;
    };
    let result = (|| -> io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = std::fs::File::create(&path)?;
        for line in lines {
            writeln!(file, "{line}")?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        eprintln!("mods: could not write {}: {error}", path.display());
    }
}

/// One mod of a recorded mod set.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModRecord {
    pub key: String,
    pub version: String,
}

/// The mods a session runs with, in the order they apply: what a
/// `.lycostate` records. Empty means no mods.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModSet {
    #[serde(default)]
    pub mods: Vec<ModRecord>,
    /// The mod set's content fingerprint, in hex, when any replacement applied.
    #[serde(default)]
    pub fingerprint: Option<String>,
}

impl ModSet {
    fn from_report(report: &session::ModsReport) -> Self {
        Self {
            mods: report
                .active_mods()
                .into_iter()
                .map(|(key, version)| ModRecord { key, version })
                .collect(),
            fingerprint: report.fingerprint.map(|bytes| hex(&bytes)),
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        })
}

/// The mods the loaded game runs with now: none when no layer is installed
/// (no game loaded, mods off, or nothing applied).
pub fn active_mod_set() -> ModSet {
    if installed_layer().is_none() {
        return ModSet::default();
    }
    mods_state::report()
        .map(|report| ModSet::from_report(&report))
        .unwrap_or_default()
}

fn describe_mod(record: &ModRecord) -> String {
    if record.version.is_empty() {
        record.key.clone()
    } else {
        format!("{} {}", record.key, record.version)
    }
}

fn describe_mods(mods: &[ModRecord]) -> String {
    if mods.is_empty() {
        "none".to_owned()
    } else {
        mods.iter().map(describe_mod).collect::<Vec<_>>().join(", ")
    }
}

/// Why a state saved with `saved` cannot load with `active`, or `None` when
/// they are the same mod set.
pub fn mod_set_difference(saved: &ModSet, active: &ModSet) -> Option<String> {
    if saved == active {
        return None;
    }
    if saved.mods == active.mods {
        return Some(format!(
            "This state was saved with mods {}, whose files have changed since; it needs the same mod files.",
            describe_mods(&saved.mods)
        ));
    }
    let saved_text = if saved.mods.is_empty() {
        "no mods".to_owned()
    } else {
        format!("mods {}", describe_mods(&saved.mods))
    };
    Some(format!(
        "This state was saved with {saved_text}; now active: {}.",
        describe_mods(&active.mods)
    ))
}

/// `slot-NN.mods.txt` beside `slot-NN.lycorissave`.
pub fn sidecar_path(save_path: &Path) -> PathBuf {
    save_path.with_extension("mods.txt")
}

const SIDECAR_HEADER: &str = "# Mods active when this slot was saved: mod id, a tab, its version.";

fn sidecar_text(mods: &[ModRecord]) -> String {
    let mut text = String::from(SIDECAR_HEADER);
    text.push('\n');
    for record in mods {
        text.push_str(&record.key);
        text.push('\t');
        text.push_str(&record.version);
        text.push('\n');
    }
    text
}

fn parse_sidecar(text: &str) -> Vec<ModRecord> {
    text.lines()
        .map(|line| line.trim_end_matches('\r'))
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
        .map(|line| match line.rsplit_once('\t') {
            Some((key, version)) => ModRecord {
                key: key.trim().to_owned(),
                version: version.trim().to_owned(),
            },
            None => ModRecord {
                key: line.trim().to_owned(),
                version: String::new(),
            },
        })
        .collect()
}

/// The active mods a save slot records: those not marked save-safe.
fn save_slot_mods() -> Vec<ModRecord> {
    if installed_layer().is_none() {
        return Vec::new();
    }
    mods_state::report()
        .map(|report| {
            report
                .save_slot_mods()
                .into_iter()
                .map(|(key, version)| ModRecord { key, version })
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn slot_mod_list() -> String {
    sidecar_text(&save_slot_mods())
}

/// The recorded mods of a slot that are not active now (or are active in
/// another version), described for the warning. A mod now marked save-safe
/// is left out.
fn missing_mods(
    recorded: &[ModRecord],
    active: &[ModRecord],
    save_safe: &BTreeSet<String>,
) -> Vec<String> {
    recorded
        .iter()
        .filter(|record| !save_safe.contains(&record.key))
        .filter_map(
            |record| match active.iter().find(|now| now.key == record.key) {
                None => Some(describe_mod(record)),
                Some(now) if now.version != record.version => Some(format!(
                    "{} (now {})",
                    describe_mod(record),
                    if now.version.is_empty() {
                        "no version"
                    } else {
                        &now.version
                    }
                )),
                Some(_) => None,
            },
        )
        .collect()
}

fn missing_warning(slot: u8, missing: &[String]) -> Option<String> {
    (!missing.is_empty()).then(|| {
        format!(
            "Slot {slot} was saved with mods that are not active now: {}. Loading it anyway.",
            missing.join(", ")
        )
    })
}

/// Read the game data and mod list from the same atomic slot snapshot.
pub(crate) fn load_slot(
    store: &lycoris_engine::normal_save::SaveStore,
    slot: u8,
    equipment: Option<lycoris_engine::keyblade_save::SaveEquipment>,
) -> io::Result<lycoris_engine::normal_save::SaveGame> {
    let (save, embedded) = store.load_with_mods(slot, equipment.as_ref())?;
    let text = match embedded {
        Some(text) => text,
        None => std::fs::read_to_string(sidecar_path(&store.slot_path(slot)?)).unwrap_or_default(),
    };
    let save_safe = mods_state::report()
        .map(|report| report.save_safe_keys())
        .unwrap_or_default();
    let missing = missing_mods(&parse_sidecar(&text), &active_mod_set().mods, &save_safe);
    if let Some(warning) = missing_warning(slot, &missing) {
        eprintln!("mods: {warning}");
        post_notice(warning);
    }
    Ok(save)
}

static NOTICE: Mutex<Option<String>> = Mutex::new(None);

/// A short warning for the game window to show for a few seconds.
pub fn post_notice(message: String) {
    *NOTICE.lock().unwrap_or_else(PoisonError::into_inner) = Some(message);
}

/// The warning posted since the last call, if any.
pub fn take_notice() -> Option<String> {
    NOTICE.lock().unwrap_or_else(PoisonError::into_inner).take()
}

#[cfg(test)]
#[path = "../tests/unit/mods_load/tests.rs"]
mod tests;
