//! Listing the `mods` folder.
//!
//! A mod is a sub-folder that holds `mod.toml` (at its top or inside its single
//! top-level folder) or a .zip or .lycohearts archive (case-insensitive).
//! Entries whose names start with `.` are ignored, as are folders without a
//! manifest and other files.
//!
//! **Order:** by file or folder name (with the `.zip` extension), comparing
//! ASCII letters case-insensitively and every other byte as is (so `B.zip`
//! sorts after `a`, and non-ASCII names sort by their UTF-8 bytes); two names
//! equal under that rule fall back to plain byte order. Later mods win.
use crate::{manifest::ModManifest, package::ModPackage};
use std::{
    cmp::Ordering,
    fs, io,
    path::{Path, PathBuf},
};

/// Hearts packages use the ZIP container with a distinct discovery extension.
pub fn is_hearts_archive(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lycohearts"))
}

/// One entry of the `mods` folder.
#[derive(Clone, Debug)]
pub struct FoundMod {
    /// The folder or file name inside `mods`.
    pub file_name: String,
    pub path: PathBuf,
    pub package: Result<ModPackage, String>,
    /// `Err` also when the package could not be opened.
    pub manifest: Result<ModManifest, String>,
}

impl FoundMod {
    /// Open the package at `path` and read its manifest; never fails.
    pub fn load(file_name: String, path: PathBuf) -> Self {
        let package = ModPackage::open(&path).map_err(|e| e.to_string());
        Self::from_package(file_name, path, package)
    }

    fn from_package(file_name: String, path: PathBuf, package: Result<ModPackage, String>) -> Self {
        let manifest = match &package {
            Ok(package) => package.manifest(),
            Err(e) => Err(format!("the mod cannot be opened: {e}")),
        };
        Self {
            file_name,
            path,
            package,
            manifest,
        }
    }
}

/// The mod order (see the module documentation).
pub fn compare_names(a: &str, b: &str) -> Ordering {
    let fold = |s: &str| {
        s.bytes()
            .map(|b| b.to_ascii_lowercase())
            .collect::<Vec<u8>>()
    };
    fold(a)
        .cmp(&fold(b))
        .then_with(|| a.as_bytes().cmp(b.as_bytes()))
}

/// Every mod in `mods_dir`, in mod order. A missing folder gives an empty
/// list; a folder that cannot be listed gives one entry carrying the error.
pub fn discover(mods_dir: &Path) -> Vec<FoundMod> {
    let entries = match fs::read_dir(mods_dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => {
            let name = mods_dir
                .file_name()
                .map_or_else(|| "mods".to_owned(), |n| n.to_string_lossy().into_owned());
            let error = format!("the mods folder cannot be read: {e}");
            return vec![FoundMod::from_package(
                name,
                mods_dir.to_path_buf(),
                Err(error),
            )];
        }
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                let error = format!("an entry of the mods folder cannot be read: {e}");
                found.push(FoundMod::from_package(
                    "?".to_owned(),
                    mods_dir.to_path_buf(),
                    Err(error),
                ));
                continue;
            }
        };
        let path = entry.path();
        let os_name = entry.file_name();
        let name = os_name.to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let is_dir = match fs::metadata(&path) {
            Ok(meta) => meta.is_dir(),
            Err(e) => {
                found.push(FoundMod::from_package(name, path, Err(e.to_string())));
                continue;
            }
        };
        let is_zip = !is_dir
            && Path::new(&os_name)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
        if !is_dir && !is_zip && !is_hearts_archive(&path) {
            continue;
        }
        if os_name.to_str().is_none() {
            let error = "the name is not valid Unicode; rename it".to_owned();
            found.push(FoundMod::from_package(name, path, Err(error)));
            continue;
        }
        match ModPackage::open(&path) {
            // A folder without mod.toml is not a mod.
            Err(e) if is_dir && e.kind() == io::ErrorKind::NotFound => {}
            package => {
                found.push(FoundMod::from_package(
                    name,
                    path,
                    package.map_err(|e| e.to_string()),
                ));
            }
        }
    }
    found.sort_by(|a, b| compare_names(&a.file_name, &b.file_name));
    found
}
