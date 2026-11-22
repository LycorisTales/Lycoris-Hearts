//! Switch Pro Controllers (057e:2009) on USB. The pad reports nothing useful
//! until the host handshakes with it and selects the full input report, which
//! its HID interface then streams; DirectInput can't decode that report. Over
//! Bluetooth Windows' own HID driver already works and is left to DirectInput.
//! The reader is `switch2`'s: it only needs the HID interface path.
use crate::InputError;
use std::time::{Duration, Instant};
use windows::Win32::{
    Devices::HumanInterfaceDevice::{
        HIDD_ATTRIBUTES, HIDP_CAPS, HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetHidGuid,
        HidD_GetPreparsedData, HidP_GetCaps, PHIDP_PREPARSED_DATA,
    },
    Foundation::{CloseHandle, ERROR_IO_PENDING, HANDLE, WAIT_OBJECT_0},
    Storage::FileSystem::{ReadFile, WriteFile},
    System::{
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        Threading::{CreateEventW, ResetEvent, WaitForSingleObject},
    },
};

pub(crate) const VENDOR: u16 = crate::switch2::VENDOR;
pub(crate) const PRO: u16 = 0x2009;

/// USB start-up commands (output report 0x80), the sequence the Linux kernel
/// and SDL send. Each is answered by input report 0x81 echoing the command:
/// handshake, 3 Mbaud, handshake again, then "talk HID only, never time out".
const START_UP: [u8; 4] = [0x02, 0x03, 0x02, 0x04];
/// The last start-up command is never answered.
const UNANSWERED: u8 = 0x04;
/// Rumble data meaning "off", carried by every subcommand report.
const NEUTRAL_RUMBLE: [u8; 8] = [0x00, 0x01, 0x40, 0x40, 0x00, 0x01, 0x40, 0x40];
/// Subcommand 0x03: select the input report. 0x30 is the standard full report.
const SET_REPORT_MODE: (u8, u8) = (0x03, 0x30);
/// Subcommand 0x30: player 1's light.
const PLAYER_LIGHT: (u8, u8) = (0x30, 0x01);

fn error(e: windows::core::Error) -> InputError {
    InputError(e.to_string())
}

/// Whether a HID interface path belongs to the USB pad. Bluetooth paths spell
/// the ids `vid&0002057e_pid&2009`, so they never match.
pub(crate) fn is_usb(path: &str) -> bool {
    path.to_ascii_lowercase()
        .contains(&format!("vid_{VENDOR:04x}&pid_{PRO:04x}"))
}

/// The HID interfaces of attached USB Pro Controllers.
pub(crate) fn pro_paths() -> Vec<String> {
    crate::switch2::interface_paths(&unsafe { HidD_GetHidGuid() }, PRO)
}

/// Output report 0x01 carrying one subcommand: counter, rumble, id, argument.
fn subcommand(counter: u8, (id, argument): (u8, u8)) -> [u8; 12] {
    let mut report = [0u8; 12];
    report[0] = 0x01;
    report[1] = counter & 0x0f;
    report[2..10].copy_from_slice(&NEUTRAL_RUMBLE);
    report[10] = id;
    report[11] = argument;
    report
}

/// Pads an output report to the length Windows demands for this interface.
fn padded(report: &[u8], length: usize) -> Vec<u8> {
    let mut padded = report.to_vec();
    padded.resize(length.max(report.len()), 0);
    padded
}

/// How long a pad whose start-up failed is left alone before another try.
/// Every attempt opens with a handshake, which interrupts a pad that is
/// already sending input, so trying on every refresh would cut its input for
/// a moment each time.
const RETRY: Duration = Duration::from_secs(30);

/// Pads this process has started, held open while the pad stays attached. A
/// pad another program holds (Steam) was started by that program.
#[derive(Default)]
pub(crate) struct Starter {
    started: Vec<Started>,
    /// Pads whose start-up failed, and when.
    failed: Vec<(String, Instant)>,
}
struct Started {
    path: String,
    file: HANDLE,
}
impl Drop for Started {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.file) };
    }
}
impl Starter {
    pub(crate) fn start_attached(&mut self) {
        let paths = pro_paths();
        // A pad replugged on the same path keeps its path but not its handle,
        // which the system invalidates when the pad goes: that pad is new, and
        // unstarted.
        self.started
            .retain(|started| paths.contains(&started.path) && alive(started.file));
        self.failed.retain(|(path, _)| paths.contains(path));
        for path in paths {
            if self.started.iter().any(|started| started.path == path) {
                continue;
            }
            let waiting = self
                .failed
                .iter()
                .any(|(failed, at)| *failed == path && at.elapsed() < RETRY);
            if waiting {
                continue;
            }
            self.failed.retain(|(failed, _)| *failed != path);
            match start(path.clone()) {
                Ok(started) => self.started.push(started),
                Err(_) => self.failed.push((path, Instant::now())),
            }
        }
    }
}

/// Whether a handle still belongs to an attached pad.
fn alive(file: HANDLE) -> bool {
    let mut attributes = HIDD_ATTRIBUTES {
        Size: size_of::<HIDD_ATTRIBUTES>() as u32,
        ..Default::default()
    };
    unsafe { HidD_GetAttributes(file, &mut attributes) }
}

fn start(path: String) -> Result<Started, InputError> {
    let file = crate::switch2::open(&path)?;
    // Wrap first so every exit below closes the handle.
    let started = Started { path, file };
    let mut data = PHIDP_PREPARSED_DATA::default();
    if !unsafe { HidD_GetPreparsedData(file, &mut data) } {
        return Err(InputError("Switch Pro HID caps unreadable".into()));
    }
    let mut caps = HIDP_CAPS::default();
    let status = unsafe { HidP_GetCaps(data, &mut caps) };
    let _ = unsafe { HidD_FreePreparsedData(data) };
    if status.is_err() || caps.OutputReportByteLength == 0 || caps.InputReportByteLength == 0 {
        return Err(InputError("Switch Pro HID caps unreadable".into()));
    }
    let (output, input) = (
        usize::from(caps.OutputReportByteLength),
        usize::from(caps.InputReportByteLength),
    );
    let event = unsafe { CreateEventW(None, true, false, None) }.map_err(error)?;
    // A pad already sending full reports was started (by an earlier run of
    // this program, or by Steam): leave it alone, a handshake would stop it.
    let result = if streaming(file, event, input) {
        Ok(())
    } else {
        run(file, event, output, input)
    };
    let _ = unsafe { CloseHandle(event) };
    result.map(|()| started)
}

/// Whether the pad is already sending full input reports. Reads what is
/// queued, which is quick when it is streaming and costs one short wait when
/// it is silent.
fn streaming(file: HANDLE, event: HANDLE, input: usize) -> bool {
    let mut report = vec![0u8; input];
    for _ in 0..64 {
        match read(file, event, &mut report, Duration::from_millis(50)) {
            Ok(got) if got > 0 && matches!(report[0], 0x30 | 0x21) => return true,
            Ok(_) => {}
            Err(_) => return false,
        }
    }
    false
}

/// The start-up sequence, then the report mode and the light. The 0x80 steps
/// (bar the last) must each be answered; the subcommands' replies only
/// acknowledge.
fn run(file: HANDLE, event: HANDLE, output: usize, input: usize) -> Result<(), InputError> {
    let mut reply = vec![0u8; input];
    for command in START_UP {
        write(file, event, &padded(&[0x80, command], output))?;
        if command == UNANSWERED {
            continue;
        }
        // Other reports may be queued ahead of the echo.
        let mut answered = false;
        for _ in 0..64 {
            let Ok(got) = read(file, event, &mut reply, Duration::from_millis(200)) else {
                break;
            };
            if got >= 2 && reply[0] == 0x81 && reply[1] == command {
                answered = true;
                break;
            }
        }
        if !answered {
            return Err(InputError("Switch Pro did not answer its handshake".into()));
        }
    }
    for (counter, step) in [SET_REPORT_MODE, PLAYER_LIGHT].into_iter().enumerate() {
        let report = subcommand(counter as u8, step);
        write(file, event, &padded(&report, output))?;
        let _ = read(file, event, &mut reply, Duration::from_millis(200));
    }
    Ok(())
}

fn write(file: HANDLE, event: HANDLE, data: &[u8]) -> Result<(), InputError> {
    transfer(file, event, Duration::from_secs(1), |overlapped| unsafe {
        WriteFile(file, Some(data), None, Some(overlapped))
    })
    .map(|_| ())
}

fn read(
    file: HANDLE,
    event: HANDLE,
    buffer: &mut [u8],
    timeout: Duration,
) -> Result<usize, InputError> {
    transfer(file, event, timeout, |overlapped| unsafe {
        ReadFile(file, Some(&mut *buffer), None, Some(overlapped))
    })
}

/// One overlapped transfer, finished or cancelled before this returns so the
/// kernel never touches the buffers afterwards. Returns the byte count.
fn transfer(
    file: HANDLE,
    event: HANDLE,
    timeout: Duration,
    start: impl FnOnce(*mut OVERLAPPED) -> windows::core::Result<()>,
) -> Result<usize, InputError> {
    let mut overlapped = OVERLAPPED {
        hEvent: event,
        ..Default::default()
    };
    // A cancelled transfer leaves the event set.
    let _ = unsafe { ResetEvent(event) };
    if let Err(e) = start(&mut overlapped)
        && e.code() != ERROR_IO_PENDING.to_hresult()
    {
        return Err(error(e));
    }
    let mut got = 0u32;
    unsafe {
        let wait = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
        if WaitForSingleObject(event, wait) != WAIT_OBJECT_0 {
            let _ = CancelIoEx(file, Some(&overlapped));
            let _ = GetOverlappedResult(file, &overlapped, &mut got, true);
            return Err(InputError("Switch Pro transfer timed out".into()));
        }
        GetOverlappedResult(file, &overlapped, &mut got, false).map_err(error)?;
    }
    Ok(got as usize)
}
