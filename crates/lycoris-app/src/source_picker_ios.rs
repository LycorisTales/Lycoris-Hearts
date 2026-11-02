//! The iOS source picker: the system document picker hands over a copy of the
//! chosen file, which moves into the folder of `Documents` its kind belongs
//! to. A game goes into the library (`Documents/Games`) and out of backups.
use super::SourceKind;
use std::{
    io,
    path::{Path, PathBuf},
};

pub struct SourcePicker {
    picker: lycoris_platform::ios_files::DocumentPicker,
    folder: PathBuf,
    game: bool,
}

impl SourcePicker {
    pub fn open(_initial: &Path, kind: SourceKind) -> io::Result<Self> {
        let documents = crate::config::documents_dir()
            .ok_or_else(|| io::Error::other("the app has no Documents folder"))?;
        let folder = match kind {
            SourceKind::Iso => documents.join("Games"),
            SourceKind::MessageFont => documents.join("Fonts"),
            SourceKind::TitleSave => documents.join("Imports"),
            SourceKind::LycoStateLoad => documents.join("states"),
            SourceKind::Folder | SourceKind::LycoStateSave => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "on iOS, put extracted game folders and states in the app's \
                     Documents folder with the Files app",
                ));
            }
        };
        let picker =
            lycoris_platform::ios_files::DocumentPicker::present().map_err(io::Error::other)?;
        Ok(Self {
            picker,
            folder,
            game: matches!(kind, SourceKind::Iso),
        })
    }

    /// None means the picker is still open; Ok(None) is an ordinary cancel.
    pub fn poll(&mut self) -> Option<io::Result<Option<PathBuf>>> {
        let picked = self.picker.poll()?;
        Some(picked.map_or(Ok(None), |picked| {
            let path = crate::game_library::import(&picked, &self.folder)?;
            if self.game
                && let Err(error) = lycoris_platform::ios_files::exclude_from_backup(&path)
            {
                eprintln!("library: {} stays in backups: {error}", path.display());
            }
            Ok(Some(path))
        }))
    }
}
