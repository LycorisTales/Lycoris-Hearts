//! Persistent, sparse host diagnostics. Never called for ordinary frame data.
use std::{
    fs::File,
    io::Write,
    path::PathBuf,
    sync::{Mutex, OnceLock},
};

static LOG: OnceLock<Option<Mutex<File>>> = OnceLock::new();

pub(crate) fn record(message: &str) {
    eprintln!("simulation: {message}");
    let log = LOG.get_or_init(|| {
        let path = std::env::var_os("LYCORIS_ACCURACY_LOG")
            .map(PathBuf::from)
            .or_else(|| {
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()?
                    .as_secs();
                Some(
                    crate::config::config_dir()?
                        .join("diagnostics")
                        .join(format!("accuracy-{stamp}-{}.log", std::process::id())),
                )
            })?;
        let result = (|| {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            File::options().create_new(true).write(true).open(&path)
        })();
        match result {
            Ok(file) => {
                eprintln!("accuracy diagnostics persisted at {}", path.display());
                Some(Mutex::new(file))
            }
            Err(error) => {
                eprintln!(
                    "accuracy diagnostic file unavailable at {}: {error}; stderr remains active",
                    path.display()
                );
                None
            }
        }
    });
    if let Some(log) = log
        && let Ok(mut file) = log.lock()
    {
        if let Err(error) = writeln!(file, "{message}").and_then(|()| file.flush()) {
            eprintln!("accuracy diagnostic write failed: {error}");
        }
    }
}
