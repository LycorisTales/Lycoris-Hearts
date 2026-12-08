//! Mods at game load and unload, the mod set a saved state records, and the
//! sidecar beside each save slot.
//!
//! A game load resolves the mods (`lycoris_mods::session::load`) and installs
//! their layer under `lycoris_formats::source::open_source` before any of the
//! session's readers open the disc; an unload removes the layer. The report
//! stays in [`crate::mods_state`] for the Settings → Mods page.
//!
//! Save games are never modified (the original game must still load them). A
//! `slot-NN.mods.txt` beside `slot-NN.lycorissave` lists the mods that were
//! active when the slot was written; loading a slot whose mods are not active
//! now shows a warning and loads anyway.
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

/// Resolve and install the mods for the game at `game_path`. With `enabled`
/// false (`--no-mods`, or a verification or capture run) no mod is looked at
/// and no layer is installed. Never fails: problems go to the report and the
/// log.
pub fn load_for_game(game_path: &Path, enabled: bool) {
    let Some(mods_dir) = mods_state::mods_dir() else {
        install_layer(None);
        lycoris_formats::voice_cast::set_mod_story_speakers(Default::default());
        mods_state::set_report(None);
        eprintln!("mods: no documents folder; mods are not loaded");
        return;
    };
    let loaded = if enabled {
        // Created even when empty, so the folder shows in the iOS Files app
        // and Settings' Open Mods Folder has somewhere to go.
        if let Err(error) = std::fs::create_dir_all(&mods_dir) {
            eprintln!(
                "mods: could not create the mods folder {}: {error}",
                mods_dir.display()
            );
        }
        let enabled = mods_state::enabled_path()
            .map(|path| session::read_enabled(&path))
            .unwrap_or_default();
        let limit = usize::try_from(DEFAULT_READ_LIMIT).unwrap_or(usize::MAX);
        let voices = session::VoiceDiscs {
            language_of: Arc::new(disc_voice_language),
            log: Arc::new(append_log),
        };
        session::load(game_path, &mods_dir, &enabled, &voices, limit)
    } else {
        session::turned_off(&mods_dir)
    };
    let mut report = loaded.report;
    // Program text: only lines the settings text already has.
    let mut text = std::collections::HashMap::new();
    for (key, line) in loaded.settings_text {
        if crate::settings_text::has_key(&key) {
            text.insert(key, line);
        } else {
            report.problems.push(format!(
                "builtin/ui/settings-text: `{key}` is not a line of the port's text"
            ));
        }
    }
    crate::settings_text::set_overrides((!text.is_empty()).then_some(text));
    mods_state::set_logo_png(loaded.logo_png);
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

const SIDECAR_HEADER: &str = "# Mods active when this slot was saved: mod id, a tab, its version. The save itself is unchanged.";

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

/// After a successful save to `save_path`: list the active mods that are not
/// save-safe beside it, or remove the list when there are none. The save file
/// is not touched.
pub fn record_sidecar(save_path: &Path) {
    let mods = save_slot_mods();
    let path = sidecar_path(save_path);
    let result = if mods.is_empty() {
        match std::fs::remove_file(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    } else {
        std::fs::write(&path, sidecar_text(&mods))
    };
    if let Err(error) = result {
        eprintln!(
            "mods: could not update the save's mod list {}: {error}",
            path.display()
        );
    }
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

/// After a successful load of `slot` from `save_path`: when its sidecar
/// lists mods that are not active now, post a warning (the load continues).
pub fn check_sidecar(slot: u8, save_path: &Path) {
    let Ok(text) = std::fs::read_to_string(sidecar_path(save_path)) else {
        return;
    };
    let save_safe = mods_state::report()
        .map(|report| report.save_safe_keys())
        .unwrap_or_default();
    let missing = missing_mods(&parse_sidecar(&text), &active_mod_set().mods, &save_safe);
    if let Some(warning) = missing_warning(slot, &missing) {
        eprintln!("mods: {warning}");
        post_notice(warning);
    }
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
