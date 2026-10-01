//! Native Windows source picker, with no additional crate or unsafe code.
//!
//! The fixed embedded script only shows the OS dialog. Paths are child-process
//! environment data, never PowerShell code. The UI polls; a bounded pipe reader
//! prevents either a long path or the modal dialog from blocking rendering.
use std::{
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

const MAX_REPLY_BYTES: u64 = 128 * 1024;

#[derive(Clone, Copy)]
pub enum SourceKind {
    Iso,
    Folder,
    /// One extracted current-format title payload. Validation remains in the
    /// session-profile importer; the dialog only chooses a path.
    TitleSave,
    /// Three locally extracted SAC reference files, chosen together as an
    /// override of automatic game-source extraction. Each file is verified.
    AudioTables,
    MovieDecoder,
    /// Optional replacement message font; rendering validates the selected file.
    MessageFont,
    /// Destination for one native save-state container. The suggested path is
    /// passed to the fixed helper as environment data, never script text.
    LycoStateSave,
    /// One existing native save-state container.
    LycoStateLoad,
}

pub struct SourcePicker {
    child: Child,
    reply: Receiver<io::Result<Vec<u8>>>,
    received: Option<Vec<u8>>,
}

impl SourcePicker {
    pub fn open(initial: &Path, kind: SourceKind) -> io::Result<Self> {
        let mut child = command(initial)?
            .env(
                "LYCORIS_SOURCE_PICKER_KIND",
                match kind {
                    SourceKind::Iso => "iso",
                    SourceKind::Folder => "folder",
                    SourceKind::TitleSave => "title-save",
                    SourceKind::AudioTables => "audio-tables",
                    SourceKind::MovieDecoder => "movie-decoder",
                    SourceKind::MessageFont => "message-font",
                    SourceKind::LycoStateSave => "lycostate-save",
                    SourceKind::LycoStateLoad => "lycostate-load",
                },
            )
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let (sender, reply) = mpsc::sync_channel(1);
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::other("source picker has no reply pipe"));
        };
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
            Ok(Some(status)) if !status.success() => Some(Err(io::Error::other(
                "Windows could not open the source picker",
            ))),
            Ok(Some(_)) => self.received.take().map(|bytes| {
                let path = String::from_utf8(bytes)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
                Ok((!path.is_empty()).then(|| PathBuf::from(path)))
            }),
        }
    }

    /// The multi-selection form: one path per line, in the dialog's own order.
    ///
    /// `Ok(empty)` is an ordinary cancel, exactly as [`Self::poll`]'s `None`
    /// path is. Only [`SourceKind::AudioTables`] ever returns more than one.
    pub fn poll_many(&mut self) -> Option<io::Result<Vec<PathBuf>>> {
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
            Ok(Some(status)) if !status.success() => Some(Err(io::Error::other(
                "Windows could not open the source picker",
            ))),
            Ok(Some(_)) => self.received.take().map(|bytes| {
                let text = String::from_utf8(bytes)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
                Ok(text
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(PathBuf::from)
                    .collect())
            }),
        }
    }
}

impl Drop for SourcePicker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(windows)]
fn command(initial: &Path) -> io::Result<Command> {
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
        .env("LYCORIS_SOURCE_PICKER_PATH", initial);
    Ok(command)
}

#[cfg(not(windows))]
fn command(_initial: &Path) -> io::Result<Command> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "native source picker is available on Windows; use Recent or --game-path",
    ))
}
