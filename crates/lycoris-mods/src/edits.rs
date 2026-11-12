//! `[[patch]]` as edits of the bytes a target holds.
//!
//! The mod layer reads what the target holds when the edit runs (earlier
//! mods' changes included), decodes a one-block SLZ chain, hands the bytes to
//! the edit and stores the result through the same rebuild as a
//! `[[replace]]` ([`crate::disc`]). Events, scripts and their messages are not
//! patched here: they are edited in an editor and replaced whole (user
//! decision, 2026-11-11).
use crate::{
    disc::Edit,
    manifest::PatchEdit,
    resolve::{Change, ModTarget, Operation},
};
use lycoris_formats::{item_parameters, rebuild::Target, vfs::Address};
use std::io;

/// The disc data an edit operation works on, and the edit: `None` for a
/// `[[replace]]`, an addition or a built-in target.
pub fn edit_for(operation: &Operation) -> Option<(Target, Box<Edit>)> {
    let (ModTarget::Item(record), Change::Patch(edit)) = (&operation.what, &operation.change)
    else {
        return None;
    };
    let record = *record;
    let edit = edit.clone();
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
    Some((table, Box::new(apply)))
}
