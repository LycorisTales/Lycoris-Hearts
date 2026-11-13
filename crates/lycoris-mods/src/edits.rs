//! Edits of the bytes a target holds: `[[patch]]` item fields, and the
//! sources the loader compiles (`.evds` scripts, `.txt` message texts,
//! `items.toml`).
//!
//! The mod layer reads what the target holds when the edit runs (earlier
//! mods' changes included), decodes a one-block SLZ chain, hands the bytes to
//! the edit and stores the result through the same rebuild as a
//! `[[replace]]` ([`crate::disc`]). A source that does not compile fails only
//! its own piece, which is skipped and reported; the game plays on.
use crate::{
    disc::Edit,
    manifest::PatchEdit,
    resolve::{Change, ModTarget, Operation},
    sources::{self, SourceKind},
};
use lycoris_core::GameBuild;
use lycoris_formats::{item_parameters, message_text::GlyphCodec, rebuild::Target, vfs::Address};
use std::{io, sync::Arc};

/// What compiling message texts and item names needs from the disc: its
/// build (the offset-table layout) and its glyph codec.
pub struct TextContext {
    pub build: GameBuild,
    pub codec: GlyphCodec,
}

/// Why a text cannot be compiled when the disc gave no [`TextContext`].
const NO_TEXT_CONTEXT: &str = "the disc's release could not be identified, so its text \
     (message sources and item names) cannot be compiled";

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// The disc data an edit operation works on, and the edit: `None` for a
/// `[[replace]]` of a binary piece, an addition or a built-in target.
/// `text` is the disc's [`TextContext`], which message sources and item names
/// need (`None` when it could not be read: those edits then fail).
pub fn edit_for(
    operation: &Operation,
    text: Option<&Arc<TextContext>>,
) -> Option<(Target, Box<Edit>)> {
    match (&operation.what, &operation.change) {
        (ModTarget::Item(record), Change::Patch(edit)) => Some(item_patch(*record, edit.clone())),
        (ModTarget::Disc(target), Change::Source { kind, text: source }) => {
            let source = Arc::clone(source);
            let edit: Box<Edit> = match kind {
                SourceKind::Script => Box::new(move |bytes: &[u8]| {
                    if !bytes.starts_with(b"EVD") {
                        return Err(invalid(
                            "the target is not an event script; an .evds source replaces \
                             186@<event>/<script>~0/0",
                        ));
                    }
                    sources::compile_script(&source)
                }),
                SourceKind::Messages => {
                    let context = text.cloned();
                    Box::new(move |bytes: &[u8]| {
                        let context = context.as_ref().ok_or_else(|| invalid(NO_TEXT_CONTEXT))?;
                        sources::compile_messages(bytes, &source, &context.codec, context.build)
                    })
                }
                SourceKind::Items => Box::new(|_: &[u8]| {
                    Err(invalid(
                        "an items.toml is named by the top-level `items` key",
                    ))
                }),
            };
            Some((target.clone(), edit))
        }
        (ModTarget::Disc(target), Change::Items { items, names }) => {
            let items = Arc::clone(items);
            let edit: Box<Edit> = if *names {
                let context = text.cloned();
                Box::new(move |bytes: &[u8]| {
                    let context = context.as_ref().ok_or_else(|| invalid(NO_TEXT_CONTEXT))?;
                    sources::apply_item_names(bytes, &items, &context.codec, context.build)
                })
            } else {
                Box::new(move |bytes: &[u8]| sources::apply_item_records(bytes, &items))
            };
            Some((target.clone(), edit))
        }
        _ => None,
    }
}

/// `[[patch]] item:<record>`: one field of the item parameter table.
fn item_patch(record: u32, edit: PatchEdit) -> (Target, Box<Edit>) {
    let table = Target::Vfs(Address {
        disk: lycoris_core::DiskIndex(item_parameters::ITEM_PARAMETER_DISK),
        region: None,
        steps: Vec::new(),
    });
    let apply = move |bytes: &[u8]| -> io::Result<Vec<u8>> {
        let mut table = bytes.to_vec();
        match &edit {
            PatchEdit::Field { field, value } => {
                item_parameters::set_field(&mut table, record, field, *value)?;
            }
            PatchEdit::Raw { at, width, value } => item_parameters::write_field(
                &mut table,
                record,
                *at as usize,
                usize::from(*width),
                None,
                *value,
            )?,
        }
        Ok(table)
    };
    (table, Box::new(apply))
}
