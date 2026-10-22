//! The SAC decoder tables are built in ([`lycoris_formats::sac::builtin`]),
//! identity-checked once per process and shared by every decoder.
use lycoris_formats::sac::{decoder, work::QualifiedTables};
use std::{io, sync::Arc};

/// The shared, identity-checked decoder tables.
pub fn tables() -> io::Result<Arc<decoder::Tables>> {
    Ok(QualifiedTables::builtin()?.tables)
}

#[cfg(test)]
#[path = "../tests/unit/sac_tables/tests.rs"]
mod tests;
