//! Switch 2 controllers on USB. The pad reports nothing useful until a
//! start-up sequence arrives on its vendor interface's bulk pipe (Windows
//! binds WinUSB there itself); its input reports are then read straight from
//! its HID interface, which DirectInput can't decode.
use crate::InputError;
use std::ffi::c_void;
use windows::{
    Win32::{
        Devices::{
            DeviceAndDriverInstallation::{
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Device_Interface_List_SizeW,
                CM_Get_Device_Interface_ListW, CR_SUCCESS,
            },
            HumanInterfaceDevice::{
                HIDP_CAPS, HidD_FreePreparsedData, HidD_GetHidGuid, HidD_GetPreparsedData,
                HidP_GetCaps, PHIDP_PREPARSED_DATA,
            },
            Usb::{
                PIPE_TRANSFER_TIMEOUT, USB_INTERFACE_DESCRIPTOR, UsbdPipeTypeBulk,
                WINUSB_INTERFACE_HANDLE, WINUSB_PIPE_INFORMATION, WinUsb_Free, WinUsb_Initialize,
                WinUsb_QueryInterfaceSettings, WinUsb_QueryPipe, WinUsb_ReadPipe,
                WinUsb_SetPipePolicy, WinUsb_WritePipe,
            },
        },
        Foundation::{
            CloseHandle, ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, HANDLE,
        },
        Storage::FileSystem::{
            CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ,
            FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile,
        },
        System::{
            IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
            Threading::CreateEventW,
        },
    },
    core::{GUID, HSTRING, PCWSTR},
};

pub(crate) const VENDOR: u16 = 0x057e;
pub(crate) const PRO: u16 = 0x2069;
/// The vendor interface's device interface class, from the pad's own descriptors.
const VENDOR_INTERFACE: GUID = GUID::from_u128(0x6f13725e_ef0e_4fd3_ae5f_b2de989ec825);

/// Start-up commands, each followed by the pad's reply: the same sequence
/// SDL sends. The second-last selects input report 0x05.
const START_UP: [&[u8]; 10] = [
    &[0x07, 0x91, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00],
    &[
        0x0c, 0x91, 0x00, 0x02, 0x00, 0x04, 0x00, 0x00, 0x27, 0x00, 0x00, 0x00,
    ],
    &[0x11, 0x91, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00],
    &[
        0x0a, 0x91, 0x00, 0x08, 0x00, 0x14, 0x00, 0x00, 0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0x35, 0x00, 0x46, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    ],
    &[
        0x0c, 0x91, 0x00, 0x04, 0x00, 0x04, 0x00, 0x00, 0x27, 0x00, 0x00, 0x00,
    ],
    &[0x01, 0x91, 0x00, 0x0c, 0x00, 0x00, 0x00, 0x00],
    &[0x01, 0x91, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00],
    &[
        0x08, 0x91, 0x00, 0x02, 0x00, 0x04, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00,
    ],
    &[
        0x03, 0x91, 0x00, 0x0a, 0x00, 0x04, 0x00, 0x00, 0x05, 0x00, 0x00, 0x00,
    ],
    &[
        0x03, 0x91, 0x00, 0x0d, 0x00, 0x08, 0x00, 0x00, 0x01, 0x00, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff,
    ],
];
/// Player 1's light.
const PLAYER_LIGHT: &[u8] = &[
    0x09, 0x91, 0x00, 0x07, 0x00, 0x08, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];

fn error(e: windows::core::Error) -> InputError {
    InputError(e.to_string())
}

pub(crate) fn interface_paths(class: &GUID, product: u16) -> Vec<String> {
    let needle = format!("vid_{VENDOR:04x}&pid_{product:04x}");
    let mut len = 0u32;
    unsafe {
        if CM_Get_Device_Interface_List_SizeW(
            &mut len,
            class,
            PCWSTR::null(),
            CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
        ) != CR_SUCCESS
        {
            return Vec::new();
        }
        let mut list = vec![0u16; len as usize];
        if CM_Get_Device_Interface_ListW(
            class,
            PCWSTR::null(),
            &mut list,
            CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
        ) != CR_SUCCESS
        {
            return Vec::new();
        }
        list.split(|c| *c == 0)
            .filter(|path| !path.is_empty())
            .map(String::from_utf16_lossy)
            .filter(|path| path.to_ascii_lowercase().contains(&needle))
            .collect()
    }
}

pub(crate) fn open(path: &str) -> Result<HANDLE, InputError> {
    unsafe {
        CreateFileW(
            &HSTRING::from(path),
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OVERLAPPED,
            None,
        )
    }
    .map_err(error)
}

/// The HID interfaces of attached Switch 2 Pro Controllers.
pub(crate) fn pro_paths() -> Vec<String> {
    interface_paths(&unsafe { HidD_GetHidGuid() }, PRO)
}

/// Vendor interfaces this process has started, held open while the pad stays
/// attached. A pad another program holds (Steam) was started by that program.
#[derive(Default)]
pub(crate) struct Starter {
    started: Vec<Started>,
}
struct Started {
    path: String,
    file: HANDLE,
    usb: WINUSB_INTERFACE_HANDLE,
}
impl Drop for Started {
    fn drop(&mut self) {
        unsafe {
            if !self.usb.is_invalid() {
                let _ = WinUsb_Free(self.usb);
            }
            let _ = CloseHandle(self.file);
        }
    }
}
impl Starter {
    pub(crate) fn start_attached(&mut self) {
        let paths = interface_paths(&VENDOR_INTERFACE, PRO);
        self.started.retain(|started| paths.contains(&started.path));
        for path in paths {
            if !self.started.iter().any(|started| started.path == path)
                && let Ok(started) = start(path)
            {
                self.started.push(started);
            }
        }
    }
}

fn start(path: String) -> Result<Started, InputError> {
    let file = open(&path)?;
    let mut started = Started {
        path,
        file,
        usb: WINUSB_INTERFACE_HANDLE::default(),
    };
    unsafe { WinUsb_Initialize(file, &mut started.usb) }.map_err(error)?;
    let usb = started.usb;
    let mut descriptor = USB_INTERFACE_DESCRIPTOR::default();
    unsafe { WinUsb_QueryInterfaceSettings(usb, 0, &mut descriptor) }.map_err(error)?;
    let (mut out_pipe, mut in_pipe) = (None, None);
    for index in 0..descriptor.bNumEndpoints {
        let mut pipe = WINUSB_PIPE_INFORMATION::default();
        unsafe { WinUsb_QueryPipe(usb, 0, index, &mut pipe) }.map_err(error)?;
        if pipe.PipeType == UsbdPipeTypeBulk {
            if pipe.PipeId & 0x80 == 0 {
                out_pipe.get_or_insert(pipe.PipeId);
            } else {
                in_pipe.get_or_insert(pipe.PipeId);
            }
        }
    }
    let (Some(out_pipe), Some(in_pipe)) = (out_pipe, in_pipe) else {
        return Err(InputError(
            "Switch 2 vendor interface has no bulk pipes".into(),
        ));
    };
    for (pipe, timeout_ms) in [(out_pipe, 1000u32), (in_pipe, 100)] {
        unsafe {
            WinUsb_SetPipePolicy(
                usb,
                pipe,
                PIPE_TRANSFER_TIMEOUT,
                size_of::<u32>() as u32,
                (&timeout_ms as *const u32).cast::<c_void>(),
            )
        }
        .map_err(error)?;
    }
    // Synchronous transfers write their byte count, so it needs a home.
    for command in START_UP.into_iter().chain([PLAYER_LIGHT]) {
        let mut sent = 0u32;
        unsafe { WinUsb_WritePipe(usb, out_pipe, command, Some(&mut sent), None) }
            .map_err(error)?;
        // The reply only acknowledges; a missing one isn't fatal.
        let mut reply = [0u8; 64];
        let mut got = 0u32;
        let _ = unsafe { WinUsb_ReadPipe(usb, in_pipe, Some(&mut reply), Some(&mut got), None) };
    }
    Ok(started)
}

/// Overlapped reads of one pad's input reports, keeping the newest.
pub(crate) struct Reader {
    path: String,
    handle: HANDLE,
    event: HANDLE,
    overlapped: Box<OVERLAPPED>,
    buffer: Box<[u8]>,
    pending: bool,
    latest: Option<Box<[u8]>>,
}
impl Reader {
    pub(crate) fn open(path: &str) -> Result<Self, InputError> {
        let handle = open(path)?;
        let close = |e: InputError| {
            let _ = unsafe { CloseHandle(handle) };
            e
        };
        let mut data = PHIDP_PREPARSED_DATA::default();
        if !unsafe { HidD_GetPreparsedData(handle, &mut data) } {
            return Err(close(InputError("Switch 2 HID caps unreadable".into())));
        }
        let mut caps = HIDP_CAPS::default();
        let status = unsafe { HidP_GetCaps(data, &mut caps) };
        let _ = unsafe { HidD_FreePreparsedData(data) };
        if status.is_err() || caps.InputReportByteLength == 0 {
            return Err(close(InputError("Switch 2 HID caps unreadable".into())));
        }
        let event = unsafe { CreateEventW(None, true, false, None) }
            .map_err(error)
            .map_err(close)?;
        Ok(Self {
            path: path.to_owned(),
            handle,
            event,
            overlapped: Box::new(OVERLAPPED {
                hEvent: event,
                ..Default::default()
            }),
            buffer: vec![0u8; usize::from(caps.InputReportByteLength)].into_boxed_slice(),
            pending: false,
            latest: None,
        })
    }
    pub(crate) fn path(&self) -> &str {
        &self.path
    }
    /// Takes every report queued since the last call and returns the newest
    /// seen so far. An error means the pad is gone.
    pub(crate) fn drain(&mut self) -> Result<Option<&[u8]>, InputError> {
        // The driver queues a bounded number of reports.
        for _ in 0..256 {
            if !self.pending {
                let started = unsafe {
                    ReadFile(
                        self.handle,
                        Some(&mut self.buffer[..]),
                        None,
                        Some(&mut *self.overlapped),
                    )
                };
                if let Err(e) = started
                    && e.code() != ERROR_IO_PENDING.to_hresult()
                {
                    return Err(error(e));
                }
                self.pending = true;
            }
            let mut got = 0u32;
            match unsafe { GetOverlappedResult(self.handle, &*self.overlapped, &mut got, false) } {
                Ok(()) => {
                    self.pending = false;
                    let len = (got as usize).min(self.buffer.len());
                    self.latest = Some(self.buffer[..len].into());
                }
                Err(e) if e.code() == ERROR_IO_INCOMPLETE.to_hresult() => break,
                Err(e) => {
                    self.pending = false;
                    return Err(error(e));
                }
            }
        }
        Ok(self.latest.as_deref())
    }
}
impl Drop for Reader {
    fn drop(&mut self) {
        unsafe {
            if self.pending {
                let _ = CancelIoEx(self.handle, Some(&*self.overlapped));
                let mut got = 0u32;
                let _ = GetOverlappedResult(self.handle, &*self.overlapped, &mut got, true);
            }
            let _ = CloseHandle(self.event);
            let _ = CloseHandle(self.handle);
        }
    }
}
