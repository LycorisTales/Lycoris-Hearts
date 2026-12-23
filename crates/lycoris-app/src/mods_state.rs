//! The mods report of the current (or last) game load, shared between the
//! game-load code that builds it and the Settings → Mods page that shows it.
//!
//! Mods are resolved when a game loads (`lycoris_mods::session::load`); the
//! report stays after an unload so the page can still show what happened.
//! Changes made on the page apply at the next game load.
use lycoris_mods::session::ModsReport;
use std::{
    path::PathBuf,
    sync::{Arc, PoisonError, RwLock},
};

static REPORT: RwLock<Option<Arc<ModsReport>>> = RwLock::new(None);
static LOGO_PNG: RwLock<Option<Arc<[u8]>>> = RwLock::new(None);
static KH2_EFFECTS: RwLock<Option<Arc<[u8]>>> = RwLock::new(None);
static KH2_COMMAND_MENU: RwLock<Option<Arc<[u8]>>> = RwLock::new(None);

/// Record the PNG a mod gives for the boot logo (`builtin/boot/enix-logo`),
/// or `None` for the disc's own logo.
pub fn set_logo_png(png: Option<Arc<[u8]>>) {
    *LOGO_PNG.write().unwrap_or_else(PoisonError::into_inner) = png;
}

/// The PNG the active mods give for the boot logo, if any.
pub fn logo_png() -> Option<Arc<[u8]>> {
    LOGO_PNG
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Record the effect table a mod gives for feature `kh2-combo`
/// (`builtin/kh2/effects`), or `None`.
pub fn set_kh2_effects(bytes: Option<Arc<[u8]>>) {
    *KH2_EFFECTS.write().unwrap_or_else(PoisonError::into_inner) = bytes;
}

/// The effect table the active mods give for feature `kh2-combo`, if any.
pub fn kh2_effects() -> Option<Arc<[u8]>> {
    KH2_EFFECTS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Record the battle command menu art a mod gives for feature `kh2-combo`
/// (`builtin/kh2/command-menu`), or `None`.
pub fn set_kh2_command_menu(bytes: Option<Arc<[u8]>>) {
    *KH2_COMMAND_MENU
        .write()
        .unwrap_or_else(PoisonError::into_inner) = bytes;
}

/// The battle command menu art the active mods give, if any.
pub fn kh2_command_menu() -> Option<Arc<[u8]>> {
    KH2_COMMAND_MENU
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Record the report of the game load that just happened.
pub fn set_report(report: Option<ModsReport>) {
    *REPORT.write().unwrap_or_else(PoisonError::into_inner) = report.map(Arc::new);
}

/// The last game load's report, if a game has loaded since launch.
pub fn report() -> Option<Arc<ModsReport>> {
    REPORT
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// The `mods` folder: inside the player's documents folder (the app's
/// Documents on iOS, shown in the Files app; `%APPDATA%\Lycoris Hearts` on
/// Windows; Application Support on macOS).
pub fn mods_dir() -> Option<PathBuf> {
    crate::config::documents_dir().map(|dir| lycoris_mods::session::mods_dir(&dir))
}

/// The list of mods switched on in Settings → Mods (a mod not listed is off,
/// so a new mod starts off).
pub fn enabled_path() -> Option<PathBuf> {
    crate::config::config_dir().map(|dir| lycoris_mods::session::enabled_path(&dir))
}

/// Whether an active mod switches port feature `name` on (`features` in its
/// `mod.toml`; the names are `lycoris_mods::manifest::FEATURES`). Off when no
/// game is loaded or mods are off for this launch.
pub fn feature_enabled(name: &str) -> bool {
    report().is_some_and(|report| report.features.contains(name))
}

/// The number `key` that an active mod sets for port feature `feature` (its
/// `mod.toml` table, e.g. `[global-friend-exp] percent = 50`). `None` when no
/// mod sets it, no game is loaded or mods are off for this launch.
pub fn feature_settings(feature: &str) -> Option<std::collections::BTreeMap<String, i64>> {
    report()?.settings.get(feature).cloned()
}

/// Only version 1 saves need the original equipment mapping.
pub fn save_equipment() -> Option<lycoris_engine::keyblade_save::SaveEquipment> {
    if !feature_enabled("kh2-combo") {
        return None;
    }
    let settings = feature_settings("kh2-combo")?;
    Some(lycoris_engine::keyblade_save::SaveEquipment {
        keyblades: lycoris_engine::combat::kh2_combo::Keyblades::from_settings(&settings)
            .ok()??,
        legacy_weapon: settings
            .get("keyblade_fallback")
            .and_then(|id| u16::try_from(*id).ok())
            .unwrap_or(81),
        sora_armor: settings.get("sora_armor") == Some(&1),
    })
}

/// The number `key` that an active mod sets for port feature `feature`.
pub fn feature_number(feature: &str, key: &str) -> Option<i64> {
    let report = report()?;
    report.settings.get(feature)?.get(key).copied()
}
