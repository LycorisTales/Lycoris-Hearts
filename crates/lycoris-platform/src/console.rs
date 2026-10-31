//! Where the game's text output goes.
//!
//! A normal launch (an Explorer double-click, a shortcut, Finder, the Dock)
//! shows no console window, so [`init`] points stdout and stderr at a per-run
//! log file and [`report_fatal`] shows a message box. A launch from a command
//! line, a terminal, a batch file or cargo prints there as before, and a
//! redirect the launcher set up (`2> file`, a pipe) is kept. iOS always logs
//! to a file. Other hosts keep their standard streams unchanged for now.
use std::{
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
    sync::OnceLock,
};

#[cfg(target_vendor = "apple")]
#[allow(unsafe_code)]
mod apple;
#[cfg(windows)]
#[allow(unsafe_code)]
mod windows;

/// Where stdout and stderr ended up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    /// The terminal or redirect the process was started with.
    Inherited,
    /// A log file, because nothing else would receive the text.
    LogFile,
}

struct Routing {
    output: Output,
    log: Option<PathBuf>,
}

static ROUTING: OnceLock<Routing> = OnceLock::new();

/// Log files kept in the directory, the new one included.
const KEPT_LOGS: usize = 10;

/// Route stdout and stderr once, before anything prints. `header` starts a
/// new log file. Later calls return the first decision.
pub fn init(header: &str) -> Output {
    ROUTING.get_or_init(|| route(header)).output
}

/// The log file this run writes, when output goes to one.
pub fn log_file() -> Option<&'static Path> {
    ROUTING.get().and_then(|routing| routing.log.as_deref())
}

/// Tell the user why the game is stopping. Text output already carries the
/// message; this adds a message box only when nobody would see that text.
pub fn report_fatal(message: &str) {
    let Some(routing) = ROUTING.get() else {
        return;
    };
    if routing.output != Output::LogFile {
        return;
    }
    let mut text = message.to_owned();
    if let Some(log) = &routing.log {
        text.push_str("\n\nDetails are in the log file:\n");
        text.push_str(&log.display().to_string());
    }
    #[cfg(windows)]
    windows::message_box("Lycoris Tales", &text);
    #[cfg(target_vendor = "apple")]
    apple::alert("Lycoris Tales", &text);
}

#[cfg(windows)]
fn route(header: &str) -> Routing {
    use std::io::Write as _;
    let (output, log) = windows::route(|| {
        let (mut file, path) = open_log(&windows::log_directory(), &windows::local_stamp()).ok()?;
        let _ = writeln!(file, "{header}");
        Some((file, path))
    });
    Routing { output, log }
}

#[cfg(target_vendor = "apple")]
fn route(header: &str) -> Routing {
    use std::io::Write as _;
    let (output, log) = apple::route(|| {
        let (mut file, path) = open_log(&apple::log_directory(), &apple::local_stamp()).ok()?;
        let _ = writeln!(file, "{header}");
        Some((file, path))
    });
    Routing { output, log }
}

#[cfg(not(any(windows, target_vendor = "apple")))]
fn route(_header: &str) -> Routing {
    Routing {
        output: Output::Inherited,
        log: None,
    }
}

/// A new `lycoris-<stamp>.log` in `directory`, after removing the oldest
/// logs beyond [`KEPT_LOGS`].
#[cfg_attr(not(any(windows, target_vendor = "apple")), allow(dead_code))]
fn open_log(directory: &Path, stamp: &str) -> io::Result<(File, PathBuf)> {
    fs::create_dir_all(directory)?;
    prune(directory, KEPT_LOGS - 1);
    for attempt in 0..100u32 {
        let name = if attempt == 0 {
            format!("lycoris-{stamp}.log")
        } else {
            format!("lycoris-{stamp}-{attempt}.log")
        };
        let path = directory.join(name);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((file, path)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("no free log file name"))
}

/// Keep the newest `keep` game logs; other files are never touched.
#[cfg_attr(not(any(windows, target_vendor = "apple")), allow(dead_code))]
fn prune(directory: &Path, keep: usize) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let mut logs: Vec<_> = entries
        .filter_map(Result::ok)
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.starts_with("lycoris-") && name.ends_with(".log")
        })
        .filter_map(|entry| {
            let metadata = entry.metadata().ok()?;
            metadata
                .is_file()
                .then(|| (metadata.modified().ok(), entry.path()))
        })
        .collect();
    logs.sort_by(|a, b| b.cmp(a));
    for (_, path) in logs.into_iter().skip(keep) {
        let _ = fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn prune_keeps_the_newest_game_logs_only() -> io::Result<()> {
        let directory =
            std::env::temp_dir().join(format!("lycoris-platform-prune-{}", std::process::id()));
        fs::create_dir_all(&directory)?;
        for index in 0..5 {
            let (mut file, _) = open_log(&directory, &format!("2026-01-0{index}"))?;
            writeln!(file, "{index}")?;
            file.sync_all()?;
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        fs::write(directory.join("notes.txt"), "kept")?;
        prune(&directory, 2);
        let mut names: Vec<_> = fs::read_dir(&directory)?
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        fs::remove_dir_all(&directory)?;
        assert_eq!(
            names,
            [
                "lycoris-2026-01-03.log",
                "lycoris-2026-01-04.log",
                "notes.txt"
            ]
        );
        Ok(())
    }
}
