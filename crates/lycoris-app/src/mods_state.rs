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
/// Documents on iOS, shown in the Files app; `%APPDATA%\Lycoris Tales` on
/// Windows; Application Support on macOS).
pub fn mods_dir() -> Option<PathBuf> {
    crate::config::documents_dir().map(|dir| lycoris_mods::session::mods_dir(&dir))
}

/// The list of mods switched on in Settings → Mods (a mod not listed is off,
/// so a new mod starts off).
pub fn enabled_path() -> Option<PathBuf> {
    crate::config::config_dir().map(|dir| lycoris_mods::session::enabled_path(&dir))
}
