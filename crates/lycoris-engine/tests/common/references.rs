use std::{io, path::PathBuf};

/// Resolve a private reference fixture only when the caller explicitly supplies it.
pub fn path(relative: &str) -> io::Result<PathBuf> {
    let root = std::env::var_os("LYCORIS_ENGINE_REFERENCES").ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "set LYCORIS_ENGINE_REFERENCES to the reference fixture directory",
        )
    })?;
    Ok(PathBuf::from(root).join(relative))
}

pub fn read(relative: &str) -> io::Result<Vec<u8>> {
    std::fs::read(path(relative)?)
}
