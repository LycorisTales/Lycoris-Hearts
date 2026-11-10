//! The iOS game library. Games are copied into the app, as media players
//! take in videos: `Documents/Games` holds every ISO (or extracted game
//! folder) the app can boot, and the Files app and Finder show it. "Add
//! Game…" imports through the system document picker; files dropped into
//! `Documents` (or arriving in `Documents/Inbox` from "Open in") are moved in
//! the next time the library is read. The file operations are plain and
//! portable; only iOS shows the library.
use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// One game the library can boot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LibraryEntry {
    pub path: PathBuf,
    pub name: String,
    pub bytes: u64,
}

impl LibraryEntry {
    /// "4.3 GB", for the list.
    pub(crate) fn size_label(&self) -> String {
        if self.path.is_dir() {
            return "Folder".into();
        }
        format!("{:.1} GB", self.bytes as f64 / 1e9)
    }
}

/// A recent game's row (desktop): an ISO or extracted folder that is still
/// there, named by its file name. Gone or unreadable: no row.
pub(crate) fn entry_for(path: &Path) -> Option<LibraryEntry> {
    let metadata = std::fs::metadata(path).ok()?;
    let name = path
        .file_stem()
        .or_else(|| path.file_name())?
        .to_string_lossy()
        .into_owned();
    Some(LibraryEntry {
        path: path.to_path_buf(),
        name,
        bytes: if metadata.is_file() {
            metadata.len()
        } else {
            0
        },
    })
}

/// `Documents/Games`, on iOS.
pub(crate) fn games_dir() -> Option<PathBuf> {
    cfg!(target_os = "ios")
        .then(crate::config::documents_dir)
        .flatten()
        .map(|documents| documents.join("Games"))
}

fn is_iso(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("iso"))
}

/// The library's games by name: ISOs, and folders (an extracted game).
pub(crate) fn scan(games: &Path) -> Vec<LibraryEntry> {
    let Ok(entries) = fs::read_dir(games) else {
        return Vec::new();
    };
    let mut library: Vec<LibraryEntry> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            let metadata = entry.metadata().ok()?;
            let name = path.file_stem()?.to_string_lossy().into_owned();
            if metadata.is_file() && is_iso(&path) {
                Some(LibraryEntry {
                    bytes: metadata.len(),
                    path,
                    name,
                })
            } else if metadata.is_dir() && !name.starts_with('.') {
                Some(LibraryEntry {
                    bytes: folder_bytes(&path),
                    path,
                    name,
                })
            } else {
                None
            }
        })
        .collect();
    library.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    library
}

fn folder_bytes(folder: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(folder) else {
        return 0;
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let metadata = entry.metadata().ok()?;
            Some(if metadata.is_dir() {
                folder_bytes(&entry.path())
            } else {
                metadata.len()
            })
        })
        .sum()
}

/// Move ISOs left directly in `documents` or in its `Inbox` into `games`.
/// Returns where each one landed.
pub(crate) fn adopt_loose(documents: &Path, games: &Path) -> Vec<PathBuf> {
    let mut moved = Vec::new();
    for folder in [documents.to_path_buf(), documents.join("Inbox")] {
        let Ok(entries) = fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if path.is_file() && is_iso(&path) {
                match import(&path, games) {
                    Ok(landed) => moved.push(landed),
                    Err(error) => eprintln!("library: could not move {}: {error}", path.display()),
                }
            }
        }
    }
    moved
}

/// Move `picked` into `folder` under its own name (numbered if taken).
/// Within the app's container this is a rename, so a 4 GB ISO is not copied
/// a second time; across volumes it falls back to copy-and-remove.
pub(crate) fn import(picked: &Path, folder: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    let name = picked
        .file_name()
        .ok_or_else(|| io::Error::other("the picked file has no name"))?;
    let mut target = folder.join(name);
    let stem = Path::new(name)
        .file_stem()
        .unwrap_or(name)
        .to_string_lossy()
        .into_owned();
    let extension = Path::new(name)
        .extension()
        .map(|extension| format!(".{}", extension.to_string_lossy()))
        .unwrap_or_default();
    let mut ordinal = 2;
    while target.exists() {
        target = folder.join(format!("{stem} {ordinal}{extension}"));
        ordinal += 1;
    }
    if fs::rename(picked, &target).is_err() {
        fs::copy(picked, &target)?;
        let _ = fs::remove_file(picked);
    }
    Ok(target)
}

/// Delete a game's copy from the library, to free its space.
pub(crate) fn remove(path: &Path) -> io::Result<()> {
    if path.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

/// A remembered absolute path from an earlier install: iOS moves the app's
/// container on reinstall, so look for the same name in today's library.
pub(crate) fn relocate(remembered: &Path) -> Option<PathBuf> {
    if remembered.exists() {
        return None;
    }
    let candidate = games_dir()?.join(remembered.file_name()?);
    candidate.exists().then_some(candidate)
}

#[cfg(test)]
#[path = "../tests/unit/game_library.rs"]
mod tests;
