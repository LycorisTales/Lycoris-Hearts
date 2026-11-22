//! Native source picker, with no additional crate or unsafe code: PowerShell
//! on Windows, `osascript` on macOS. iOS, which runs no child processes,
//! presents the system document picker and imports the copy it hands over
//! (`source_picker_ios.rs`). Linux asks the XDG desktop portal's FileChooser
//! over the session bus, framing the D-Bus messages itself
//! (`source_picker_linux.rs`).
//!
//! The fixed embedded script only shows the OS dialog. Paths are child-process
//! environment data or arguments, never script code. The UI polls; a bounded
//! pipe reader prevents either a long path or the modal dialog from blocking
//! rendering.
use std::path::{Path, PathBuf};
#[cfg(not(any(target_os = "ios", target_os = "linux")))]
use std::{
    io::{self, Read},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::Duration,
};

#[cfg(target_os = "ios")]
#[path = "source_picker_ios.rs"]
mod ios;
#[cfg(target_os = "ios")]
pub use ios::SourcePicker;

#[cfg(target_os = "linux")]
#[path = "source_picker_linux.rs"]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::SourcePicker;

#[cfg(not(any(target_os = "ios", target_os = "linux")))]
const MAX_REPLY_BYTES: u64 = 128 * 1024;
/// How much of the helper's error output a failure quotes; the rest is read
/// and dropped, so the helper never stalls on a full pipe.
#[cfg(not(any(target_os = "ios", target_os = "linux")))]
const MAX_COMPLAINT_BYTES: u64 = 4 * 1024;

#[derive(Clone, Copy)]
pub enum SourceKind {
    Iso,
    Folder,
    /// One extracted current-format title payload. Validation remains in the
    /// session-profile importer; the dialog only chooses a path.
    TitleSave,
    /// Optional replacement message font; rendering validates the selected file.
    MessageFont,
    /// Destination for one native save-state container. The suggested path is
    /// passed to the fixed helper as environment data, never script text.
    LycoStateSave,
    /// One existing native save-state container.
    LycoStateLoad,
}

#[cfg(not(any(target_os = "ios", target_os = "linux")))]
pub struct SourcePicker {
    child: Child,
    reply: Receiver<io::Result<Vec<u8>>>,
    received: Option<Vec<u8>>,
    /// The helper's error output, quoted when it fails.
    complaint: Receiver<String>,
}

#[cfg(not(any(target_os = "ios", target_os = "linux")))]
impl SourcePicker {
    pub fn open(initial: &Path, kind: SourceKind) -> io::Result<Self> {
        let kind = match kind {
            SourceKind::Iso => "iso",
            SourceKind::Folder => "folder",
            SourceKind::TitleSave => "title-save",
            SourceKind::MessageFont => "message-font",
            SourceKind::LycoStateSave => "lycostate-save",
            SourceKind::LycoStateLoad => "lycostate-load",
        };
        let mut child = command(initial, kind)?
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let (sender, reply) = mpsc::sync_channel(1);
        let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::other("source picker has no reply pipe"));
        };
        let (complaint_sender, complaint) = mpsc::sync_channel(1);
        if let Err(error) = thread::Builder::new()
            .name("source-picker-complaint".into())
            .spawn(move || {
                let mut stderr = stderr;
                let mut bytes = Vec::new();
                let _ = (&mut stderr)
                    .take(MAX_COMPLAINT_BYTES)
                    .read_to_end(&mut bytes);
                let _ = io::copy(&mut stderr, &mut io::sink());
                let _ = complaint_sender.send(String::from_utf8_lossy(&bytes).into_owned());
            })
        {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        if let Err(error) = thread::Builder::new()
            .name("source-picker-reply".into())
            .spawn(move || {
                let mut bytes = Vec::new();
                let result = stdout.take(MAX_REPLY_BYTES + 1).read_to_end(&mut bytes);
                let result = result.and_then(|_| {
                    if bytes.len() as u64 > MAX_REPLY_BYTES {
                        Err(io::Error::other(
                            "source picker reply exceeds its byte limit",
                        ))
                    } else {
                        Ok(bytes)
                    }
                });
                let _ = sender.send(result);
            })
        {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        Ok(Self {
            child,
            reply,
            received: None,
            complaint,
        })
    }

    /// None means the dialog is still open; Ok(None) is an ordinary cancel.
    pub fn poll(&mut self) -> Option<io::Result<Option<PathBuf>>> {
        // Read before checking exit, so an oversized reply also terminates a
        // helper that would otherwise remain blocked writing to its pipe.
        if self.received.is_none() {
            match self.reply.try_recv() {
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    return Some(Err(io::Error::other("source picker reply worker stopped")));
                }
                Ok(Err(error)) => return Some(Err(error)),
                Ok(Ok(bytes)) => self.received = Some(bytes),
            }
        }
        match self.child.try_wait() {
            Ok(None) => None,
            Err(error) => Some(Err(error)),
            Ok(Some(status)) if !status.success() => {
                // The helper has exited, so its error output ends shortly.
                let complaint = self
                    .complaint
                    .recv_timeout(Duration::from_millis(250))
                    .unwrap_or_default();
                Some(Err(io::Error::other(failure_message(&complaint))))
            }
            Ok(Some(_)) => self.received.take().map(|bytes| {
                let path = String::from_utf8(bytes)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
                // osascript ends its reply with a newline; no path does.
                let path = path.strip_suffix('\n').unwrap_or(&path);
                Ok((!path.is_empty()).then(|| PathBuf::from(path)))
            }),
        }
    }
}

#[cfg(not(any(target_os = "ios", target_os = "linux")))]
impl Drop for SourcePicker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A failed helper's message, quoting the first line of its error output
/// (osascript's `execution error: … (-number)`, say).
#[cfg_attr(target_os = "ios", allow(dead_code))]
pub(crate) fn failure_message(complaint: &str) -> String {
    const FAILED: &str = "the system could not open the source picker";
    match complaint
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
    {
        Some(line) => format!("{FAILED} ({})", line.chars().take(240).collect::<String>()),
        None => FAILED.to_owned(),
    }
}

#[cfg(windows)]
fn command(initial: &Path, kind: &str) -> io::Result<Command> {
    use std::os::windows::process::CommandExt;
    let system = std::env::var_os("SystemRoot")
        .ok_or_else(|| io::Error::other("Windows system directory is unavailable"))?;
    let executable = PathBuf::from(system).join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let mut command = Command::new(executable);
    command
        .creation_flags(0x0800_0000)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-STA",
            "-WindowStyle",
            "Hidden",
            "-Command",
        ])
        .arg(include_str!("source_picker.ps1"))
        .env("LYCORIS_SOURCE_PICKER_KIND", kind)
        .env("LYCORIS_SOURCE_PICKER_PATH", initial);
    Ok(command)
}

/// `osascript` with the dialog script; the kind, an existing starting folder
/// and a suggested file name go in as arguments.
#[cfg(target_os = "macos")]
fn command(initial: &Path, kind: &str) -> io::Result<Command> {
    let (folder, name) = macos_start(initial, std::env::var_os("HOME").map(PathBuf::from));
    let mut command = Command::new("/usr/bin/osascript");
    command
        .arg("-e")
        .arg(include_str!("source_picker.applescript"))
        .arg(kind)
        .arg(folder)
        .arg(name);
    Ok(command)
}

/// Where a macOS or Linux dialog opens, and the file name a save suggests: the
/// `initial` folder, the folder holding `initial`, else the home folder.
#[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
pub(crate) fn macos_start(initial: &Path, home: Option<PathBuf>) -> (PathBuf, String) {
    let name = initial
        .file_name()
        .filter(|_| !initial.is_dir())
        .map_or_else(
            || "save.lycostate".to_owned(),
            |name| name.to_string_lossy().into_owned(),
        );
    let folder = if initial.is_dir() {
        Some(initial.to_path_buf())
    } else {
        initial
            .parent()
            .filter(|parent| parent.is_dir())
            .map(Path::to_path_buf)
    };
    let folder = folder
        .filter(|folder| folder.is_absolute())
        .or(home.filter(|home| home.is_dir()))
        .unwrap_or_else(|| PathBuf::from("/"));
    (folder, name)
}

#[cfg(not(any(windows, target_os = "macos", target_os = "ios", target_os = "linux")))]
fn command(_initial: &Path, _kind: &str) -> io::Result<Command> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "a native source picker is not available here; use Recent or --game-path",
    ))
}

#[cfg(test)]
#[path = "../tests/unit/source_picker.rs"]
mod tests;
