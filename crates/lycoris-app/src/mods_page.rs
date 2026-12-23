//! Settings → Mods: the list the page shows and its Open Mods Folder button.
//!
//! The page lists the mods in the folder now (found again when it opens and
//! every few seconds while it is up, so mods added meanwhile show). Lycoris Hearts
//! is always on. New optional mods start switched off. Switches made
//! on the page are pending until the player leaves it: with a game loaded
//! Settings asks to restart the game (Yes writes them and restarts, No drops
//! them); with none they are written as the page closes. The wording is in
//! `settings_screens` (Settings → Game → Mods).
use lycoris_mods::{
    discover::{self, FoundMod},
    session::{self, ModState, ModsReport},
};
use std::{
    collections::BTreeSet,
    io,
    path::{Path, PathBuf},
    sync::{Arc, PoisonError, RwLock},
    time::{Duration, Instant},
};

pub(crate) const REQUIRED_ID: &str = "finalmix-combo";

/// Allow renamed Lycoris Hearts packages while keeping ordinary ZIPs optional.
fn required_zip(found: &FoundMod) -> bool {
    discover::is_hearts_archive(&found.path)
        && matches!(
            &found.package,
            Ok(lycoris_mods::package::ModPackage::Zip(_))
        )
        && found.manifest.as_ref().is_ok_and(|manifest| {
            manifest.id == REQUIRED_ID && manifest.features.iter().any(|f| f == "kh2-combo")
        })
}

/// Use the same candidates for the UI and the disc layer. Ignore obsolete
/// copies of the dependency so a leftover ZIP cannot shadow its replacement.
pub(crate) fn game_packages(dir: &Path) -> Vec<FoundMod> {
    let mut found = discover::discover(dir);
    found.retain(|entry| session::mod_key(entry) != REQUIRED_ID || required_zip(entry));
    found
}

/// One mod in the folder, as the page lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModRow {
    /// The key the on-list uses: the manifest `id`, or the file name when
    /// the manifest cannot be read.
    pub key: String,
    /// The folder or `.zip` name, which sets the order the mods apply in.
    pub file_name: String,
    /// The manifest's name, or the file name when it cannot be read.
    pub name: String,
    /// The manifest's own short description, if it has one.
    pub description: Option<String>,
    /// Why the mod cannot be read now, if it cannot.
    pub error: Option<String>,
    /// The switch as the page shows it (pending switches included).
    pub enabled: bool,
    /// Switched on but not applied at the last game load, and why.
    pub not_applied: Option<String>,
}

/// Everything the page shows.
#[derive(Clone, Debug, Default)]
pub struct ModsView {
    /// The mods folder; `None` when the platform gives no documents folder.
    pub dir: Option<PathBuf>,
    pub(crate) has_required_zip: bool,
    /// The mods in the folder now, by name.
    pub mods: Vec<ModRow>,
}

/// The page's rows from the mods found now, the switched-on keys and the
/// last game load's report.
pub fn build(
    dir: Option<PathBuf>,
    found: Vec<FoundMod>,
    enabled: &BTreeSet<String>,
    report: Option<&ModsReport>,
) -> ModsView {
    let has_required_zip = found.iter().any(required_zip);
    let mut mods: Vec<ModRow> = found
        .into_iter()
        .map(|found| {
            let key = session::mod_key(&found);
            let (name, description, error) = match &found.manifest {
                Ok(manifest) => (
                    manifest.name.clone(),
                    manifest
                        .description
                        .as_deref()
                        .map(str::trim)
                        .filter(|text| !text.is_empty())
                        .map(str::to_owned),
                    None,
                ),
                Err(error) => (found.file_name.clone(), None, Some(error.clone())),
            };
            let on = key == REQUIRED_ID || enabled.contains(&key);
            // The same mod in the same file; else the same mod renamed.
            let entry = report.and_then(|report| {
                report
                    .mods
                    .iter()
                    .find(|entry| entry.key == key && entry.file_name == found.file_name)
                    .or_else(|| report.mods.iter().find(|entry| entry.key == key))
            });
            let not_applied =
                entry
                    .filter(|entry| on && entry.enabled)
                    .and_then(|entry| match &entry.state {
                        ModState::Skipped(reason) => Some(reason.clone()),
                        ModState::Applied { .. } | ModState::Disabled => None,
                    });
            ModRow {
                key,
                file_name: found.file_name,
                name,
                description,
                error,
                enabled: on,
                not_applied,
            }
        })
        .collect();
    // Listed by name; the mods still apply in file-name order.
    mods.sort_by(|a, b| {
        (b.key == REQUIRED_ID)
            .cmp(&(a.key == REQUIRED_ID))
            .then_with(|| discover::compare_names(&a.name, &b.name))
            .then_with(|| discover::compare_names(&a.file_name, &b.file_name))
    });
    ModsView {
        dir,
        mods,
        has_required_zip,
    }
}

/// Watch directory entries rather than reopening every archive each frame.
/// A partial copy is retried when its length or write time changes.
pub(crate) struct InstallWait {
    next: Instant,
    failed: bool,
    files: Vec<(PathBuf, u64, Option<std::time::SystemTime>)>,
}

impl InstallWait {
    pub(crate) fn new(failed: bool) -> Self {
        let mut wait = Self {
            next: Instant::now(),
            failed,
            files: Vec::new(),
        };
        if let Some(dir) = crate::mods_state::mods_dir() {
            wait.changed(&dir);
        }
        wait
    }

    pub(crate) fn ready(&mut self, dir: &Path) -> bool {
        if self.changed(dir) {
            self.failed = false;
            return refresh().has_required_zip;
        }
        // The page also refreshes periodically. A writer can release a lock
        // without changing the ZIP's timestamp or length.
        !self.failed && view().has_required_zip
    }

    fn changed(&mut self, dir: &Path) -> bool {
        let now = Instant::now();
        if now < self.next {
            return false;
        }
        self.next = now + Duration::from_millis(350);
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let meta = entry.metadata().ok()?;
                Some((entry.path(), meta.len(), meta.modified().ok()))
            })
            .collect();
        files.sort();
        if files == self.files {
            return false;
        }
        self.files = files;
        true
    }
}

struct Cached {
    view: Arc<ModsView>,
    at: Instant,
}
static CACHE: RwLock<Option<Cached>> = RwLock::new(None);
/// The on-list as switched on the page, while it differs from the saved one.
static PENDING: RwLock<Option<BTreeSet<String>>> = RwLock::new(None);

/// The saved on-list.
fn saved() -> BTreeSet<String> {
    crate::mods_state::enabled_path()
        .map(|path| session::read_enabled(&path))
        .unwrap_or_default()
}

fn pending() -> Option<BTreeSet<String>> {
    PENDING
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Look at the mods folder again (the page opening, or a switch changed).
pub fn refresh() -> Arc<ModsView> {
    let dir = crate::mods_state::mods_dir();
    let found = dir.as_deref().map(game_packages).unwrap_or_default();
    let enabled = pending().unwrap_or_else(saved);
    let report = crate::mods_state::report();
    let view = Arc::new(build(dir, found, &enabled, report.as_deref()));
    *CACHE.write().unwrap_or_else(PoisonError::into_inner) = Some(Cached {
        view: view.clone(),
        at: Instant::now(),
    });
    view
}

/// Look again when the list is older than `age` (the page is up).
pub fn refresh_if_older(age: Duration) {
    let stale = CACHE
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .is_none_or(|cached| cached.at.elapsed() >= age);
    if stale {
        refresh();
    }
}

/// The list as last looked at; empty before the page first opens.
pub fn view() -> Arc<ModsView> {
    CACHE
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map(|cached| cached.view.clone())
        .unwrap_or_default()
}

/// `list` with `key` switched the other way.
fn switched(mut list: BTreeSet<String>, key: &str) -> BTreeSet<String> {
    if !list.remove(key) {
        list.insert(key.to_owned());
    }
    list
}

/// Switch the mod with `key` the other way on the page. Nothing is written:
/// the switch is pending until [`apply_pending`] or [`discard_pending`].
/// Switching it back leaves nothing pending.
pub fn switch(key: &str) {
    if key == REQUIRED_ID {
        return;
    }
    let saved = saved();
    {
        let mut pending = PENDING.write().unwrap_or_else(PoisonError::into_inner);
        let list = switched(pending.take().unwrap_or_else(|| saved.clone()), key);
        *pending = (list != saved).then_some(list);
    }
    refresh();
}

/// Whether the page holds switches not written yet.
pub fn has_pending() -> bool {
    PENDING
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .is_some()
}

/// Write the pending switches to the on-list (they apply at the next game
/// load). Kept pending when the write fails.
pub fn apply_pending() -> io::Result<()> {
    if let Some(list) = pending() {
        let path = crate::mods_state::enabled_path()
            .ok_or_else(|| io::Error::other("the settings folder is unavailable"))?;
        session::write_enabled(&path, &list)?;
        *PENDING.write().unwrap_or_else(PoisonError::into_inner) = None;
    }
    refresh();
    Ok(())
}

/// Drop the pending switches: the page shows the saved ones again.
pub fn discard_pending() {
    let had = PENDING
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        .is_some();
    if had {
        refresh();
    }
}

/// Create the mods folder if it is missing and show it in Explorer or
/// Finder. iOS cannot open a Files folder: there the folder is only
/// created, so the Files app shows it. Returns the folder.
pub fn open_folder() -> io::Result<PathBuf> {
    let dir = crate::mods_state::mods_dir()
        .ok_or_else(|| io::Error::other("the documents folder is unavailable"))?;
    std::fs::create_dir_all(&dir)?;
    show_folder(&dir)?;
    refresh();
    Ok(dir)
}

/// Explorer is a windowed program: started directly (never through `cmd`)
/// no console flashes. It exits with 1 even when it opened the folder, so
/// its status is not read.
#[cfg(windows)]
fn show_folder(dir: &Path) -> io::Result<()> {
    let explorer = std::env::var_os("SystemRoot")
        .map(|root| PathBuf::from(root).join("explorer.exe"))
        .unwrap_or_else(|| PathBuf::from("explorer.exe"));
    let child = std::process::Command::new(explorer).arg(dir).spawn()?;
    reap(child);
    Ok(())
}

#[cfg(target_os = "macos")]
fn show_folder(dir: &Path) -> io::Result<()> {
    let child = std::process::Command::new("/usr/bin/open")
        .arg(dir)
        .spawn()?;
    reap(child);
    Ok(())
}

#[cfg(target_os = "ios")]
fn show_folder(_dir: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(not(any(windows, target_os = "macos", target_os = "ios")))]
fn show_folder(dir: &Path) -> io::Result<()> {
    let child = std::process::Command::new("xdg-open").arg(dir).spawn()?;
    reap(child);
    Ok(())
}

/// Wait for the opener off the UI thread, so it leaves no zombie behind.
#[cfg(not(target_os = "ios"))]
fn reap(mut child: std::process::Child) {
    let spawned = std::thread::Builder::new()
        .name("mods-folder-opener".into())
        .spawn(move || {
            let _ = child.wait();
        });
    if let Err(error) = spawned {
        eprintln!("settings.mods stage=open-folder-wait error={error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lycoris_mods::session::ModEntry;

    fn found(file_name: &str, id: Option<&str>, description: Option<&str>) -> FoundMod {
        let manifest = match id {
            Some(id) => {
                let description = description
                    .map(|text| format!("description = \"{text}\"\n"))
                    .unwrap_or_default();
                lycoris_mods::manifest::parse(&format!(
                    "format = 1\nid = \"{id}\"\nname = \"Mod {id}\"\nversion = \"1.0\"\nauthor = \"Someone\"\n{description}"
                ))
                .map_err(|error| error.message)
            }
            None => Err("no mod.toml".to_owned()),
        };
        FoundMod {
            file_name: file_name.to_owned(),
            path: PathBuf::from(file_name),
            package: Err("not opened".to_owned()),
            manifest,
        }
    }

    fn entry(key: &str, file_name: &str, enabled: bool, state: ModState) -> ModEntry {
        ModEntry {
            key: key.to_owned(),
            file_name: file_name.to_owned(),
            name: key.to_owned(),
            version: "1.0".to_owned(),
            author: None,
            description: None,
            enabled,
            save_safe: false,
            state,
        }
    }

    /// The mods are listed by name; a mod is on only when the on-list
    /// names it (a new mod is off); the description is the manifest's own
    /// (blank is none); a bad manifest is keyed and named by its file name;
    /// only a switched-on mod the last load skipped says so.
    #[test]
    fn rows_show_name_switch_and_description() {
        let enabled = BTreeSet::from(["a".to_owned(), "c".to_owned(), "broken.zip".to_owned()]);
        let report = ModsReport {
            mods: vec![
                entry("a", "a.zip", true, ModState::Applied { pieces: 3 }),
                entry("b", "b", true, ModState::Skipped("needs x".to_owned())),
                entry("c", "c", true, ModState::Skipped("needs y".to_owned())),
            ],
            ..ModsReport::default()
        };
        let view = build(
            None,
            vec![
                found("a.zip", Some("a"), Some("  Brighter towns.  ")),
                found("b", Some("b"), Some(" ")),
                found("broken.zip", None, None),
                found("c", Some("c"), None),
                found("new", Some("new"), None),
            ],
            &enabled,
            Some(&report),
        );
        let names: Vec<_> = view.mods.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["broken.zip", "Mod a", "Mod b", "Mod c", "Mod new"]);
        let on: Vec<_> = view.mods.iter().map(|row| row.enabled).collect();
        assert_eq!(on, [true, true, false, true, false]);
        assert_eq!(view.mods[0].key, "broken.zip");
        assert!(view.mods[0].error.is_some());
        assert_eq!(view.mods[1].description.as_deref(), Some("Brighter towns."));
        assert_eq!(view.mods[2].description, None);
        let skipped: Vec<_> = view
            .mods
            .iter()
            .map(|row| row.not_applied.as_deref())
            .collect();
        assert_eq!(skipped, [None, None, None, Some("needs y"), None]);

        let no_load = build(None, vec![found("c", Some("c"), None)], &enabled, None);
        assert_eq!(no_load.mods[0].not_applied, None);
    }

    #[test]
    fn required_mod_is_pinned_and_on_even_without_preferences() {
        let view = build(
            None,
            vec![
                found("aaa.zip", Some("aaa"), None),
                found("renamed.lycohearts", Some(REQUIRED_ID), None),
            ],
            &BTreeSet::new(),
            None,
        );
        assert_eq!(view.mods[0].key, REQUIRED_ID);
        assert!(view.mods[0].enabled);
        assert!(!view.mods[1].enabled);
        assert!(!view.has_required_zip, "an ID alone is not a valid ZIP");
    }

    /// Switching twice is no switch.
    #[test]
    fn switching_back_restores_the_list() {
        let saved = BTreeSet::from(["a".to_owned()]);
        let once = switched(saved.clone(), "b");
        assert_eq!(once, BTreeSet::from(["a".to_owned(), "b".to_owned()]));
        assert_eq!(switched(once, "b"), saved);
        assert!(switched(saved, "a").is_empty());
    }
}
