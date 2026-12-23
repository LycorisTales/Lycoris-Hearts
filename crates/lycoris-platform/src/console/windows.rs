//! Win32 side of [`super`]. The game is a GUI-subsystem program, so Windows
//! gives it no console of its own.
use super::Output;
use std::{fs::File, os::windows::io::IntoRawHandle, path::PathBuf};
use windows::{
    Win32::{
        Foundation::{ERROR_ACCESS_DENIED, GENERIC_READ, GENERIC_WRITE, HANDLE},
        Storage::FileSystem::{
            CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
            FILE_TYPE_DISK, FILE_TYPE_PIPE, GetFileType, OPEN_EXISTING,
        },
        System::{
            Console::{
                ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_HANDLE,
                STD_OUTPUT_HANDLE, SetStdHandle,
            },
            SystemInformation::GetLocalTime,
        },
        UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MessageBoxW},
    },
    core::{HRESULT, HSTRING, w},
};

/// Keep each stream the launcher redirected to a file or a pipe. Point the
/// others at the parent's console when there is one, else at the log file.
pub(super) fn route(
    open_log: impl FnOnce() -> Option<(File, PathBuf)>,
) -> (Output, Option<PathBuf>) {
    let loose: Vec<STD_HANDLE> = [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
        .into_iter()
        .filter(|&stream| !redirected(stream))
        .collect();
    if loose.is_empty() {
        return (Output::Inherited, None);
    }
    if let Some(console) = parent_console() {
        point(&loose, console);
        return (Output::Inherited, None);
    }
    let Some((file, path)) = open_log() else {
        return (Output::Inherited, None);
    };
    // The log stays open, and its handle valid, for the life of the process.
    point(&loose, HANDLE(file.into_raw_handle()));
    let output = if loose.contains(&STD_ERROR_HANDLE) {
        Output::LogFile
    } else {
        Output::Inherited
    };
    (output, Some(path))
}

/// `%LOCALAPPDATA%\Lycoris Hearts\logs`: machine-local, not roaming.
pub(super) fn log_directory() -> PathBuf {
    ["LOCALAPPDATA", "APPDATA"]
        .into_iter()
        .find_map(|key| std::env::var_os(key).filter(|value| !value.is_empty()))
        .map_or_else(std::env::temp_dir, PathBuf::from)
        .join("Lycoris Hearts")
        .join("logs")
}

/// Local wall-clock time for a file name, `2026-10-30_21-05-09`.
pub(super) fn local_stamp() -> String {
    // SAFETY: GetLocalTime only fills the returned structure.
    let time = unsafe { GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02}_{:02}-{:02}-{:02}",
        time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute, time.wSecond
    )
}

pub(super) fn message_box(caption: &str, text: &str) {
    // SAFETY: both strings outlive the modal call; no owner window.
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(text),
            &HSTRING::from(caption),
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
        );
    }
}

fn redirected(stream: STD_HANDLE) -> bool {
    // SAFETY: both calls only read this process's own standard handle.
    unsafe { GetStdHandle(stream) }.is_ok_and(|handle| {
        let kind = unsafe { GetFileType(handle) };
        kind == FILE_TYPE_DISK || kind == FILE_TYPE_PIPE
    })
}

/// The console of the process that started this one: a command prompt, a
/// terminal, a batch file or cargo. None after an Explorer launch.
fn parent_console() -> Option<HANDLE> {
    // SAFETY: AttachConsole takes no pointers; CreateFileW reads a static name.
    unsafe {
        match AttachConsole(ATTACH_PARENT_PROCESS) {
            Ok(()) => {}
            Err(error) if error.code() == HRESULT::from_win32(ERROR_ACCESS_DENIED.0) => {}
            Err(_) => return None,
        }
        CreateFileW(
            w!("CONOUT$"),
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
        .ok()
    }
}

fn point(streams: &[STD_HANDLE], handle: HANDLE) {
    for &stream in streams {
        // SAFETY: the handle stays open for the life of the process.
        let _ = unsafe { SetStdHandle(stream, handle) };
    }
}
