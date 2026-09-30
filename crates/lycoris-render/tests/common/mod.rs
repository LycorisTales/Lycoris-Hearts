use std::{
    io,
    path::{Path, PathBuf},
};

/// Reference captures are optional and must be selected explicitly.
pub fn reference_path(relative: impl AsRef<Path>) -> Option<PathBuf> {
    let Some(root) = std::env::var_os("LYCORIS_RENDER_REFERENCES") else {
        eprintln!("skipped: LYCORIS_RENDER_REFERENCES is not set");
        return None;
    };
    Some(PathBuf::from(root).join(relative))
}

pub fn reference_memory(state: &str) -> io::Result<Option<Vec<u8>>> {
    let Some(path) = reference_path(Path::new("states").join(state).join("eeMemory.bin")) else {
        return Ok(None);
    };
    let memory = std::fs::read(path)?;
    if memory.len() != 32 * 1024 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "reference memory must contain 32 MiB",
        ));
    }
    Ok(Some(memory))
}
