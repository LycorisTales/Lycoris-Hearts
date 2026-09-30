//! Source-backed RMF Proper name operands. Both tables are loaded at the
//! provider preparation boundary; a message Run only reads cached glyph words.
use crate::item_window::{CharaNameWords, ItemNameWords};
use lycoris_core::GameBuild;
use lycoris_formats::source::AssetSource;
use std::io;

pub struct ProperNames {
    characters: Option<CharaNameWords>,
    items: Option<ItemNameWords>,
}

impl ProperNames {
    pub fn load(source: &dyn AssetSource, build: GameBuild) -> io::Result<Self> {
        let characters = match CharaNameWords::load(source, build) {
            Ok(table) => Some(table),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let items = match ItemNameWords::load(source, build) {
            Ok(table) => Some(table),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        Ok(Self { characters, items })
    }

    pub fn words(&self, kind: u8, id: u16) -> Option<Vec<u16>> {
        match kind {
            0 => self.characters.as_ref().map(|table| table.words(id)),
            2 => self.items.as_ref().map(|table| table.words(id)),
            _ => None,
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/proper_names/tests.rs"]
mod tests;
