//! Apple side of [`super`]. A Finder, Dock or `open` launch hands the app
//! `/dev/null` for stdout and stderr, and an iOS app has no terminal at all.
use super::Output;
use std::{
    fs::File,
    io,
    os::{
        fd::{AsFd, AsRawFd},
        unix::fs::MetadataExt,
    },
    path::PathBuf,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

/// Point each standard stream nobody receives at the log file. A terminal, a
/// pipe (`| tee`) or a file the launcher chose is kept; iOS always logs.
pub(super) fn route(
    open_log: impl FnOnce() -> Option<(File, PathBuf)>,
) -> (Output, Option<PathBuf>) {
    let loose: Vec<i32> = [
        (libc::STDOUT_FILENO, discarded(io::stdout())),
        (libc::STDERR_FILENO, discarded(io::stderr())),
    ]
    .into_iter()
    .filter(|&(_, discarded)| discarded || cfg!(target_os = "ios"))
    .map(|(stream, _)| stream)
    .collect();
    if loose.is_empty() {
        return (Output::Inherited, None);
    }
    let Some((file, path)) = open_log() else {
        return (Output::Inherited, None);
    };
    for &stream in &loose {
        // SAFETY: dup2 only replaces this process's own standard descriptor
        // with a copy of the open log; the copy outlives `file`.
        unsafe { libc::dup2(file.as_raw_fd(), stream) };
    }
    let output = if loose.contains(&libc::STDERR_FILENO) {
        Output::LogFile
    } else {
        Output::Inherited
    };
    (output, Some(path))
}

/// `~/Library/Logs/Lycoris Hearts` (Console.app lists it) on macOS;
/// `Documents/logs` on iOS, where the Files app can reach it.
pub(super) fn log_directory() -> PathBuf {
    let home = std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map_or_else(std::env::temp_dir, PathBuf::from);
    if cfg!(target_os = "ios") {
        home.join("Documents").join("logs")
    } else {
        home.join("Library").join("Logs").join("Lycoris Hearts")
    }
}

/// Local wall-clock time for a file name, `2026-10-30_21-05-09`.
pub(super) fn local_stamp() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs()) as libc::time_t;
    // SAFETY: `tm` is plain data; localtime_r reads `now` and fills `time`,
    // both owned by this frame.
    let mut time: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&now, &mut time) }.is_null() {
        return now.to_string();
    }
    format!(
        "{:04}-{:02}-{:02}_{:02}-{:02}-{:02}",
        time.tm_year + 1900,
        time.tm_mon + 1,
        time.tm_mday,
        time.tm_hour,
        time.tm_min,
        time.tm_sec
    )
}

/// A critical alert through `osascript`, the same child-process style as the
/// source picker. The text goes in as arguments, never as script source. iOS
/// can't start processes; its in-app error screen comes with the iOS port.
pub(super) fn alert(title: &str, text: &str) {
    if cfg!(target_os = "ios") {
        return;
    }
    let _ = Command::new("/usr/bin/osascript")
        .args([
            "-e",
            "on run argv",
            "-e",
            "activate",
            "-e",
            "display alert (item 1 of argv) message (item 2 of argv) as critical",
            "-e",
            "end run",
            title,
            text,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Whether text written to `stream` reaches nobody: it's `/dev/null`, or
/// closed.
fn discarded(stream: impl AsFd) -> bool {
    let Ok(target) = stream
        .as_fd()
        .try_clone_to_owned()
        .map(File::from)
        .and_then(|file| file.metadata())
    else {
        return true;
    };
    std::fs::metadata("/dev/null")
        .is_ok_and(|null| target.dev() == null.dev() && target.ino() == null.ino())
}
