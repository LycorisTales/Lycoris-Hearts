//! Source-owned tables used by the temporary native character/friend editors.
use crate::{SourceAssets, item_names, session_initializer};
use lycoris_core::DiskIndex;
use lycoris_engine::{debug_editors::DebugEditorSource, personal::PERSONAL_COUNT};
use std::io;

impl SourceAssets {
    pub(super) fn load_debug_editor_source(&self) -> io::Result<DebugEditorSource> {
        let roster = item_names::roster_layout(self.build);
        let people = session_initializer::decode_parameter_file(
            self.source.as_ref(),
            DiskIndex(18),
            PERSONAL_COUNT * roster.stride,
        )?;
        if people.len() < PERSONAL_COUNT * roster.stride {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "debug editor character table is shorter than the native roster",
            ));
        }
        let personal_names = people
            .chunks_exact(roster.stride)
            .take(PERSONAL_COUNT)
            .map(|record| {
                record[roster.offset..roster.offset + roster.words * 2]
                    .chunks_exact(2)
                    .map(|word| u16::from_le_bytes([word[0], word[1]]))
                    .take_while(|&word| word != 0)
                    .collect()
            })
            .collect();
        let layout = item_names::enemy_layout(self.build);
        let enemies = session_initializer::decode_parameter_file(
            self.source.as_ref(),
            DiskIndex(19),
            2 * 1024 * 1024,
        )?;
        if enemies.is_empty() || enemies.len() % layout.stride != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "debug editor enemy table does not contain complete native records",
            ));
        }
        // The engine's personal store already uses the English-width layout.
        // Widen only the shorter Japanese name; the trailing parameter bytes
        // retain their positions relative to the end of that name.
        let enemy_parameters = if layout.stride == 0x6c {
            enemies
        } else {
            let mut canonical = Vec::with_capacity(enemies.len() / layout.stride * 0x6c);
            for record in enemies.chunks_exact(layout.stride) {
                let mut row = [0; 0x6c];
                row[..0x2c].copy_from_slice(&record[..0x2c]);
                row[0x2c..0x2c + layout.words * 2]
                    .copy_from_slice(&record[0x2c..0x2c + layout.words * 2]);
                row[0x4c..].copy_from_slice(&record[0x2c + layout.words * 2..]);
                canonical.extend_from_slice(&row);
            }
            canonical
        };
        Ok(DebugEditorSource {
            enemy_parameters,
            personal_names,
        })
    }
}
