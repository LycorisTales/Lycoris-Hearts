use super::*;
use std::{
    ffi::c_void,
    mem::{offset_of, size_of},
};
use windows::{
    Win32::{
        Devices::HumanInterfaceDevice::*,
        Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, HINSTANCE, HWND},
        Storage::FileSystem::{
            CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
            OPEN_EXISTING, WriteFile,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::Input::XboxController::{
            XINPUT_CAPABILITIES, XINPUT_FLAG_ALL, XINPUT_GAMEPAD, XINPUT_STATE, XINPUT_VIBRATION,
            XInputGetCapabilities, XInputGetState, XInputSetState,
        },
        UI::Input::{
            GetRawInputDeviceInfoW, GetRawInputDeviceList, RAWINPUTDEVICELIST, RIDI_DEVICENAME,
        },
    },
    core::{BOOL, GUID, HSTRING, IUnknown, Interface},
};

fn error(e: windows::core::Error) -> InputError {
    InputError(e.to_string())
}
struct Entry {
    info: DeviceInfo,
    guid: Option<GUID>,
    slot: Option<u32>,
    /// The HID interface path of a recognized Sony pad, for its output reports.
    hid_path: Option<String>,
    /// The HID interface of a pad read from its own input reports.
    report_path: Option<String>,
}

/// One opened Sony HID interface: its path, handle and report capability.
struct HidOutput {
    path: String,
    handle: HANDLE,
    capability: MotorCapability,
}
impl Drop for HidOutput {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.handle) };
    }
}

#[derive(Default)]
struct NativeMotors {
    hid: Option<HidOutput>,
}
impl NativeMotors {
    fn open_hid(&mut self, path: &str, kind: DeviceKind) -> Result<&HidOutput, InputError> {
        if self.hid.as_ref().is_none_or(|hid| hid.path != path) {
            self.hid = None;
            let handle = unsafe {
                CreateFileW(
                    &HSTRING::from(path),
                    (GENERIC_READ | GENERIC_WRITE).0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAGS_AND_ATTRIBUTES(0),
                    None,
                )
            }
            .map_err(|e| InputError(format!("selected controller HID output open failed: {e}")))?;
            // Wrap first so every exit below closes the handle.
            let mut opened = HidOutput {
                path: path.to_owned(),
                handle,
                capability: MotorCapability::Unsupported,
            };
            let mut preparsed = PHIDP_PREPARSED_DATA::default();
            if unsafe { HidD_GetPreparsedData(handle, &mut preparsed) } {
                let mut caps = HIDP_CAPS::default();
                let status = unsafe { HidP_GetCaps(preparsed, &mut caps) };
                let _ = unsafe { HidD_FreePreparsedData(preparsed) };
                if status == HIDP_STATUS_SUCCESS {
                    opened.capability =
                        crate::sony::capability(kind, usize::from(caps.OutputReportByteLength));
                }
            }
            self.hid = Some(opened);
        }
        self.hid
            .as_ref()
            .ok_or_else(|| InputError("selected controller HID output is closed".into()))
    }
}
impl crate::motors::MotorTransport for NativeMotors {
    fn capability(
        &mut self,
        endpoint: &crate::motors::MotorEndpoint,
    ) -> Result<MotorCapability, InputError> {
        let slot = match endpoint {
            crate::motors::MotorEndpoint::XInput(slot) => *slot,
            crate::motors::MotorEndpoint::Hid(path) => {
                let (path, kind) = split_hid_endpoint(path)?;
                return Ok(self.open_hid(path, kind)?.capability);
            }
        };
        let mut caps = XINPUT_CAPABILITIES::default();
        let status = unsafe { XInputGetCapabilities(slot, XINPUT_FLAG_ALL, &mut caps) };
        if status != 0 {
            return Err(InputError(format!(
                "selected XInput capability failed: {status}"
            )));
        }
        // Many pads and drivers leave both the FFB flag and caps.Vibration
        // zero yet rumble; games simply call XInputSetState on any connected
        // gamepad, so a successful capability query is enough.
        let _ = caps;
        Ok(MotorCapability::XInputTwoMotor)
    }
    fn write(
        &mut self,
        endpoint: &crate::motors::MotorEndpoint,
        output: MotorOutput,
    ) -> Result<(), InputError> {
        let slot = match endpoint {
            crate::motors::MotorEndpoint::XInput(slot) => *slot,
            crate::motors::MotorEndpoint::Hid(path) => {
                let (path, kind) = split_hid_endpoint(path)?;
                let hid = self.open_hid(path, kind)?;
                let report = crate::sony::report(hid.capability, output).ok_or_else(|| {
                    InputError("selected controller HID output cannot rumble".into())
                })?;
                let written = unsafe { WriteFile(hid.handle, Some(&report), None, None) };
                if let Err(e) = written {
                    // A removed pad or a lost handle reopens on the next admission.
                    self.hid = None;
                    return Err(InputError(format!(
                        "selected controller HID output write failed: {e}"
                    )));
                }
                return Ok(());
            }
        };
        let vibration = XINPUT_VIBRATION {
            wLeftMotorSpeed: output.low_frequency,
            wRightMotorSpeed: output.high_frequency,
        };
        let status = unsafe { XInputSetState(slot, &vibration) };
        if status == 0 {
            Ok(())
        } else {
            Err(InputError(format!(
                "selected XInput motor write failed: {status}"
            )))
        }
    }
}

pub struct InputManager {
    direct: IDirectInput8W,
    window: HWND,
    entries: Vec<Entry>,
    selected: Option<String>,
    active: Option<IDirectInputDevice8W>,
    discovery: crate::discovery::Discovery<Entry>,
    motors: crate::motors::SelectedMotors<NativeMotors>,
    /// False while the host drives a DualSense's haptics: any HID rumble
    /// report would switch the pad to rumble emulation.
    hid_rumble: bool,
    reach: StickReach,
    reports: Option<crate::switch2::Reader>,
    loose: LooseSticks,
}
impl InputManager {
    /// `window_handle` is a live HWND owned by the caller. Invalid HWNDs produce
    /// Windows errors; ownership is never transferred or dereferenced by Rust.
    pub fn new(window_handle: usize) -> Result<Self, InputError> {
        let direct = create_direct()?;
        let discovery = crate::discovery::Discovery::spawn(create_provider, discover_devices)?;
        let mut result = Self {
            direct,
            window: HWND(window_handle as *mut c_void),
            entries: Vec::new(),
            selected: None,
            active: None,
            discovery,
            motors: crate::motors::SelectedMotors::new(NativeMotors::default()),
            // Off until the host chooses: even a zero rumble report switches
            // a DualSense from audio haptics to rumble emulation.
            hid_rumble: false,
            reach: StickReach::default(),
            reports: None,
            loose: LooseSticks::starting_at(SWITCH2_STICK_REACH),
        };
        result.refresh_devices()?;
        Ok(result)
    }
    pub fn selected_device(&self) -> Option<&str> {
        self.selected.as_deref()
    }
    pub fn motor_capability(&self) -> MotorCapability {
        self.motors.capability()
    }
    pub fn motor_endpoint_revision(&self) -> u64 {
        self.motors.revision()
    }
    pub fn set_motors(&mut self, output: MotorOutput) -> Result<(), InputError> {
        self.motors.submit(output)
    }
    pub fn stop_motors(&mut self) -> Result<(), InputError> {
        self.motors.stop()
    }
    /// Nothing to switch here: XInput reports whatever window is in front,
    /// and the DirectInput devices are acquired `DISCL_BACKGROUND`. The app
    /// decides whether to use what it reads.
    pub fn set_background_input(&mut self, _: bool) {}
    /// Allow or forbid HID rumble reports to the selected Sony pad.
    pub fn set_hid_rumble(&mut self, enabled: bool) {
        if self.hid_rumble == enabled {
            return;
        }
        self.hid_rumble = enabled;
        if self.slot_of_selected().is_none() {
            let _ = self.motors.release();
            self.admit_selected_hid();
        }
    }
    fn slot_of_selected(&self) -> Option<u32> {
        self.entries
            .iter()
            .find(|e| Some(e.info.id.as_str()) == self.selected.as_deref())
            .and_then(|e| e.slot)
    }
    fn admit_selected_hid(&mut self) {
        let endpoint = self
            .entries
            .iter()
            .find(|e| Some(e.info.id.as_str()) == self.selected.as_deref())
            .filter(|_| self.hid_rumble)
            .and_then(|e| {
                e.hid_path
                    .as_deref()
                    .map(|path| hid_endpoint(path, e.info.kind))
            });
        match endpoint {
            // Motor failure (another app holding the pad exclusively) never
            // blocks the DirectInput reader.
            Some(endpoint) => {
                if self.motors.admit(endpoint).is_err() {
                    self.motors.unsupported_selected_backend();
                }
            }
            None => self.motors.unsupported_selected_backend(),
        }
    }
    pub fn refresh_devices(&mut self) -> Result<Vec<DeviceInfo>, InputError> {
        if let Some(entries) = self.discovery.refresh()? {
            self.entries = entries;
        }
        // Metadata refresh never invokes a device method. Poll releases a
        // removed active controller, while preserving the explicit selected ID.
        Ok(self.entries.iter().map(|e| e.info.clone()).collect())
    }
    pub fn select_device(&mut self, id: Option<String>) -> Result<(), InputError> {
        // A saved/disconnected ID is a valid explicit selection. Clear the old
        // device first, retain this ID, and wait for discovery to reconnect it.
        // Zero the exact previous endpoint before overwriting selection/handles.
        let _ = self.motors.release();
        self.reach = StickReach::default();
        self.reports = None;
        if let Some(previous) = replace_selection(&mut self.selected, &mut self.active, id) {
            let _ = unsafe { previous.Unacquire() };
        }
        self.open_selected()
    }
    fn create(&self, guid: &GUID) -> Result<IDirectInputDevice8W, InputError> {
        create_device(&self.direct, guid)
    }
    fn release(&mut self) {
        let _ = self.motors.release();
        self.reports = None;
        if let Some(device) = self.active.take() {
            let _ = unsafe { device.Unacquire() };
        }
    }
    fn open_selected(&mut self) -> Result<(), InputError> {
        let slot = self
            .entries
            .iter()
            .find(|e| Some(e.info.id.as_str()) == self.selected.as_deref())
            .and_then(|e| e.slot);
        if let Some(slot) = slot {
            return self
                .motors
                .admit(crate::motors::MotorEndpoint::XInput(slot));
        }
        if self.entries.iter().any(|e| {
            Some(e.info.id.as_str()) == self.selected.as_deref() && e.report_path.is_some()
        }) {
            self.motors.unsupported_selected_backend();
            return Ok(());
        }
        let guid = self
            .entries
            .iter()
            .find(|e| Some(e.info.id.as_str()) == self.selected.as_deref())
            .and_then(|e| e.guid);
        let Some(guid) = guid else {
            return Ok(());
        };
        self.admit_selected_hid();
        let device = self.create(&guid)?;
        configure(&device, self.window)?;
        self.active = Some(device);
        Ok(())
    }
    pub fn poll(&mut self) -> RawInputState {
        let entry = self
            .entries
            .iter()
            .find(|e| Some(e.info.id.as_str()) == self.selected.as_deref());
        let Some(entry) = entry else {
            self.release();
            return RawInputState::default();
        };
        let available_axes =
            std::array::from_fn::<_, 8, _>(|i| entry.info.available_axes.contains(&i));
        let available_buttons =
            std::array::from_fn::<_, 128, _>(|i| entry.info.available_buttons.contains(&i));
        let available_hats =
            std::array::from_fn::<_, 4, _>(|i| entry.info.available_hats.contains(&i));
        let short_sticks = entry.info.kind == DeviceKind::SwitchPro;
        if let Some(path) = entry.report_path.clone() {
            let kind = entry.info.kind;
            return self.poll_reports(&path, kind);
        }
        if let Some(slot) = entry.slot {
            let raw = xbox(slot);
            if raw.connected {
                // Capability failure affects motors only, never connected input.
                let _ = self
                    .motors
                    .admit(crate::motors::MotorEndpoint::XInput(slot));
            } else {
                let _ = self.motors.release();
            }
            return raw;
        }
        if self.active.is_none() && self.open_selected().is_err() {
            return RawInputState::default();
        }
        let Some(device) = self.active.as_ref() else {
            return RawInputState::default();
        };
        let mut raw = DIJOYSTATE2 {
            rgdwPOV: [u32::MAX; 4],
            ..Default::default()
        };
        let ok = unsafe {
            // Poll may report NOTACQUIRED after focus changes / USB reconnect.
            // Retry acquisition once; failure yields fully neutral input.
            let _ = device.Poll();
            let first = device.GetDeviceState(
                size_of::<DIJOYSTATE2>() as u32,
                (&mut raw as *mut DIJOYSTATE2).cast(),
            );
            if first.is_ok() {
                true
            } else if device.Acquire().is_ok() {
                let _ = device.Poll();
                device
                    .GetDeviceState(
                        size_of::<DIJOYSTATE2>() as u32,
                        (&mut raw as *mut DIJOYSTATE2).cast(),
                    )
                    .is_ok()
            } else {
                false
            }
        };
        if !ok {
            self.release();
            return RawInputState::default();
        }
        let values = [
            raw.lX,
            raw.lY,
            raw.lZ,
            raw.lRx,
            raw.lRy,
            raw.lRz,
            raw.rglSlider[0],
            raw.rglSlider[1],
        ];
        let mut result = RawInputState {
            connected: true,
            ..Default::default()
        };
        for (index, present) in available_axes.into_iter().enumerate() {
            if present {
                result.axes[index] = normalize_signed(values[index], 0, 65535);
                if short_sticks {
                    result.axes[index] = self.reach.stretch(index, result.axes[index]);
                }
            }
        }
        result.buttons =
            std::array::from_fn(|i| available_buttons[i] && raw.rgbButtons[i] & 0x80 != 0);
        result.hats = std::array::from_fn(|i| {
            if available_hats[i] {
                normalize_hat(raw.rgdwPOV[i])
            } else {
                None
            }
        });
        result
    }
}
impl InputManager {
    fn poll_reports(&mut self, path: &str, kind: DeviceKind) -> RawInputState {
        if self.reports.as_ref().is_none_or(|r| r.path() != path) {
            self.reports = None;
            self.loose = LooseSticks::starting_at(SWITCH2_STICK_REACH);
            match crate::switch2::Reader::open(path) {
                Ok(reader) => self.reports = Some(reader),
                Err(_) => return RawInputState::default(),
            }
        }
        let Some(reader) = self.reports.as_mut() else {
            return RawInputState::default();
        };
        match reader.drain() {
            Ok(Some(report)) => {
                let state = match kind {
                    DeviceKind::SwitchPro => read_switch1_pro(report, &mut self.loose),
                    _ => read_switch2_pro(report, &mut self.loose),
                };
                state.unwrap_or(RawInputState {
                    connected: true,
                    ..RawInputState::default()
                })
            }
            // Attached, but no report yet.
            Ok(None) => RawInputState {
                connected: true,
                ..RawInputState::default()
            },
            Err(_) => {
                self.reports = None;
                RawInputState::default()
            }
        }
    }
}
/// Uncalibrated, the Switch 2 Pro's sticks travel about this far either side.
const SWITCH2_STICK_REACH: f32 = 0.7;
impl Drop for InputManager {
    fn drop(&mut self) {
        self.release();
    }
}

/// The discovery worker's own DirectInput object and started Switch 2 pads.
struct Provider {
    direct: IDirectInput8W,
    switch1: crate::switch1::Starter,
    switch2: crate::switch2::Starter,
}
fn create_provider() -> Result<Provider, InputError> {
    Ok(Provider {
        direct: create_direct()?,
        switch1: crate::switch1::Starter::default(),
        switch2: crate::switch2::Starter::default(),
    })
}

fn create_direct() -> Result<IDirectInput8W, InputError> {
    unsafe {
        let module = GetModuleHandleW(None).map_err(error)?;
        let mut raw = std::ptr::null_mut();
        DirectInput8Create(
            HINSTANCE(module.0),
            DIRECTINPUT_VERSION,
            &IDirectInput8W::IID,
            &mut raw,
            None::<&IUnknown>,
        )
        .map_err(error)?;
        Ok(IDirectInput8W::from_raw(raw))
    }
}

fn create_device(direct: &IDirectInput8W, guid: &GUID) -> Result<IDirectInputDevice8W, InputError> {
    let mut device = None;
    unsafe {
        direct
            .CreateDevice(guid, &mut device, None::<&IUnknown>)
            .map_err(error)?;
    }
    device.ok_or_else(|| InputError("DirectInput returned no device".into()))
}

// Called exclusively by the discovery worker with its independently created
// DirectInput object. Only Entry's owned strings, capabilities and GUID values
// leave this function; none of its temporary device interfaces are transferred.
fn discover_devices(provider: &mut Provider) -> Result<Vec<Entry>, InputError> {
    provider.switch1.start_attached();
    provider.switch2.start_attached();
    let direct = &provider.direct;
    let mut instances = Vec::<DIDEVICEINSTANCEW>::new();
    unsafe {
        // EnumDevices calls the callback synchronously and cannot retain it.
        direct
            .EnumDevices(
                DI8DEVCLASS_GAMECTRL,
                Some(enumerate),
                (&mut instances as *mut Vec<DIDEVICEINSTANCEW>).cast(),
                DIEDFL_ATTACHEDONLY,
            )
            .map_err(error)?;
    }
    let excluded = xinput_products();
    let mut entries = Vec::new();
    for slot in 0..4 {
        let mut state = XINPUT_STATE::default();
        if unsafe { XInputGetState(slot, &mut state) } == 0 {
            entries.push(Entry {
                info: DeviceInfo {
                    id: format!("xinput:{slot}"),
                    name: format!("Xbox controller {}", slot + 1),
                    kind: DeviceKind::Xbox,
                    vendor_id: None,
                    product_id: None,
                    axis_count: 6,
                    button_count: 10,
                    hat_count: 1,
                    available_axes: (0..6).collect(),
                    available_buttons: (0..10).collect(),
                    available_hats: vec![0],
                },
                guid: None,
                slot: Some(slot),
                hid_path: None,
                report_path: None,
            });
        }
    }
    let wired_pros = crate::switch1::pro_paths();
    for instance in instances {
        let vid = (instance.guidProduct.data1 & 0xffff) as u16;
        let pid = (instance.guidProduct.data1 >> 16) as u16;
        let Ok(device) = create_device(direct, &instance.guidInstance) else {
            continue;
        };
        // Prefer the exact device interface path. The raw-input product
        // fallback covers drivers without DIPROP_GUIDANDPATH support.
        let mut path = DIPROPGUIDANDPATH {
            diph: DIPROPHEADER {
                dwSize: size_of::<DIPROPGUIDANDPATH>() as u32,
                dwHeaderSize: size_of::<DIPROPHEADER>() as u32,
                dwObj: 0,
                dwHow: DIPH_DEVICE,
            },
            ..Default::default()
        };
        let known_path =
            unsafe { device.GetProperty(12usize as *const GUID, &mut path.diph) }.is_ok();
        let interface_path = known_path.then(|| String::from_utf16_lossy(&path.wszPath));
        let is_shadow = is_xinput_duplicate(interface_path.as_deref(), vid, pid, &excluded);
        // Switch 2 pads and wired Pro Controllers are read from their own
        // reports below; a Bluetooth Pro Controller stays on DirectInput.
        // DirectInput decodes the wired pad's full reports with a descriptor
        // for another layout, so it must never read one. Without an exact path,
        // a wired pad attached means the instance is taken to be it.
        let wired_pro = (vid, pid) == (crate::switch1::VENDOR, crate::switch1::PRO)
            && interface_path
                .as_deref()
                .map_or(!wired_pros.is_empty(), crate::switch1::is_usb);
        if is_shadow || wired_pro || (vid, pid) == (crate::switch2::VENDOR, crate::switch2::PRO) {
            continue;
        }
        let mut caps = DIDEVCAPS {
            dwSize: size_of::<DIDEVCAPS>() as u32,
            ..Default::default()
        };
        if unsafe { device.GetCapabilities(&mut caps) }.is_err() {
            continue;
        }
        let mut controls = Controls::default();
        if unsafe {
            device.EnumObjects(
                Some(enumerate_objects),
                (&mut controls as *mut Controls).cast(),
                DIDFT_ALL,
            )
        }
        .is_err()
        {
            continue;
        }
        controls.sort();
        let kind =
            classify_reported_device(vid, pid, &controls.axes, &controls.buttons, &controls.hats);
        let hid_path = interface_path
            .filter(|_| matches!(kind, DeviceKind::DualShock4 | DeviceKind::DualSense))
            .map(|path| path.trim_end_matches('\0').to_owned());
        let len = instance
            .tszInstanceName
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(instance.tszInstanceName.len());
        let axes = controls.axes.len();
        let buttons = controls.buttons.len();
        let hats = controls.hats.len();
        entries.push(Entry {
            info: DeviceInfo {
                id: format!("directinput:{:?}", instance.guidInstance),
                name: String::from_utf16_lossy(&instance.tszInstanceName[..len]),
                kind,
                vendor_id: Some(vid),
                product_id: Some(pid),
                axis_count: axes.min(8),
                button_count: buttons.min(128),
                hat_count: hats.min(4),
                available_axes: controls.axes,
                available_buttons: controls.buttons,
                available_hats: controls.hats,
            },
            guid: Some(instance.guidInstance),
            slot: None,
            hid_path,
            report_path: None,
        });
    }
    for path in wired_pros {
        entries.push(Entry {
            info: DeviceInfo {
                id: format!("hid:{}", path.to_ascii_lowercase()),
                name: DeviceKind::SwitchPro.friendly_name().into(),
                kind: DeviceKind::SwitchPro,
                vendor_id: Some(crate::switch1::VENDOR),
                product_id: Some(crate::switch1::PRO),
                axis_count: 4,
                button_count: 14,
                hat_count: 1,
                available_axes: vec![0, 1, 3, 4],
                available_buttons: (0..14).collect(),
                available_hats: vec![0],
            },
            guid: None,
            slot: None,
            hid_path: None,
            report_path: Some(path),
        });
    }
    for path in crate::switch2::pro_paths() {
        entries.push(Entry {
            info: DeviceInfo {
                id: format!("hid:{}", path.to_ascii_lowercase()),
                name: DeviceKind::Switch2Pro.friendly_name().into(),
                kind: DeviceKind::Switch2Pro,
                vendor_id: Some(crate::switch2::VENDOR),
                product_id: Some(crate::switch2::PRO),
                axis_count: 4,
                button_count: 17,
                hat_count: 1,
                available_axes: vec![0, 1, 3, 4],
                available_buttons: (0..17).collect(),
                available_hats: vec![0],
            },
            guid: None,
            slot: None,
            hid_path: None,
            report_path: Some(path),
        });
    }
    Ok(entries)
}

unsafe extern "system" fn enumerate(
    instance: *mut DIDEVICEINSTANCEW,
    context: *mut c_void,
) -> BOOL {
    // Both pointers are supplied by EnumDevices for this synchronous call.
    if !instance.is_null() && !context.is_null() {
        unsafe {
            (&mut *context.cast::<Vec<DIDEVICEINSTANCEW>>()).push(*instance);
        }
    }
    BOOL(1)
}

#[derive(Default)]
struct Controls {
    axes: Vec<usize>,
    buttons: Vec<usize>,
    hats: Vec<usize>,
}
impl Controls {
    fn sort(&mut self) {
        self.axes.sort_unstable();
        self.axes.dedup();
        self.buttons.sort_unstable();
        self.buttons.dedup();
        self.hats.sort_unstable();
        self.hats.dedup();
    }
    fn record(&mut self, object: &DIDEVICEOBJECTINSTANCEW) {
        if object.dwType & (DIDFT_NODATA | DIDFT_OUTPUT) != 0 {
            return;
        }
        let instance = ((object.dwType & DIDFT_INSTANCEMASK) >> 8) as usize;
        if object.dwType & DIDFT_ABSAXIS != 0 {
            let guid = object.guidType;
            let axes = [
                GUID_XAxis,
                GUID_YAxis,
                GUID_ZAxis,
                GUID_RxAxis,
                GUID_RyAxis,
                GUID_RzAxis,
            ];
            if let Some(index) = axes.iter().position(|g| *g == guid) {
                self.axes.push(index);
            } else if guid == GUID_Slider {
                if !self.axes.contains(&6) {
                    self.axes.push(6);
                } else if !self.axes.contains(&7) {
                    self.axes.push(7);
                }
            }
        } else if object.dwType & DIDFT_BUTTON != 0 && instance < 128 {
            self.buttons.push(instance);
        } else if object.dwType & DIDFT_POV != 0 && instance < 4 {
            self.hats.push(instance);
        }
    }
}
unsafe extern "system" fn enumerate_objects(
    object: *mut DIDEVICEOBJECTINSTANCEW,
    context: *mut c_void,
) -> BOOL {
    // EnumObjects supplies live pointers and invokes this only synchronously.
    if !object.is_null() && !context.is_null() {
        unsafe {
            (&mut *context.cast::<Controls>()).record(&*object);
        }
    }
    BOOL(1)
}

fn configure(device: &IDirectInputDevice8W, window: HWND) -> Result<(), InputError> {
    let guids = [
        GUID_XAxis,
        GUID_YAxis,
        GUID_ZAxis,
        GUID_RxAxis,
        GUID_RyAxis,
        GUID_RzAxis,
        GUID_Slider,
        GUID_Slider,
    ];
    let offsets = [
        offset_of!(DIJOYSTATE2, lX),
        offset_of!(DIJOYSTATE2, lY),
        offset_of!(DIJOYSTATE2, lZ),
        offset_of!(DIJOYSTATE2, lRx),
        offset_of!(DIJOYSTATE2, lRy),
        offset_of!(DIJOYSTATE2, lRz),
        offset_of!(DIJOYSTATE2, rglSlider),
        offset_of!(DIJOYSTATE2, rglSlider) + 4,
    ];
    let mut objects = Vec::<DIOBJECTDATAFORMAT>::new();
    // DIDFT_OPTIONAL (SDK macro) permits generic pads with fewer controls.
    const OPTIONAL: u32 = 0x8000_0000;
    for i in 0..8 {
        objects.push(DIOBJECTDATAFORMAT {
            pguid: &guids[i],
            dwOfs: offsets[i] as u32,
            dwType: DIDFT_AXIS | DIDFT_ANYINSTANCE | OPTIONAL,
            dwFlags: DIDOI_ASPECTPOSITION,
        });
    }
    for i in 0..4 {
        objects.push(DIOBJECTDATAFORMAT {
            pguid: &GUID_POV,
            dwOfs: (offset_of!(DIJOYSTATE2, rgdwPOV) + i * 4) as u32,
            dwType: DIDFT_POV | ((i as u32) << 8) | OPTIONAL,
            dwFlags: 0,
        });
    }
    for i in 0..128 {
        objects.push(DIOBJECTDATAFORMAT {
            pguid: &GUID_Button,
            dwOfs: (offset_of!(DIJOYSTATE2, rgbButtons) + i) as u32,
            dwType: DIDFT_BUTTON | ((i as u32) << 8) | OPTIONAL,
            dwFlags: 0,
        });
    }
    let mut format = DIDATAFORMAT {
        dwSize: size_of::<DIDATAFORMAT>() as u32,
        dwObjSize: size_of::<DIOBJECTDATAFORMAT>() as u32,
        dwFlags: DIDF_ABSAXIS,
        dwDataSize: size_of::<DIJOYSTATE2>() as u32,
        dwNumObjs: objects.len() as u32,
        rgodf: objects.as_mut_ptr(),
    };
    unsafe {
        // DirectInput copies the format before returning; local buffers live
        // through this call. The device receives only a borrowed HWND value.
        device.SetDataFormat(&mut format).map_err(error)?;
        device
            .SetCooperativeLevel(window, DISCL_BACKGROUND | DISCL_NONEXCLUSIVE)
            .map_err(error)?;
        // Set one range for every axis. Reject failures rather than interpreting
        // an unknown hardware range as the standard normalization range.
        let mut range = DIPROPRANGE {
            diph: DIPROPHEADER {
                dwSize: size_of::<DIPROPRANGE>() as u32,
                dwHeaderSize: size_of::<DIPROPHEADER>() as u32,
                dwObj: 0,
                dwHow: DIPH_DEVICE,
            },
            lMin: 0,
            lMax: 65535,
        };
        // DIPROP_* uses MAKE_DIPROP small pointer identifiers, not an ordinary
        // GUID address (the generated constant is a GUID value, not a pointer).
        // DirectInput interprets address 4 as DIPROP_RANGE and never dereferences
        // it. A generic dangling GUID pointer would encode the wrong property.
        #[allow(clippy::manual_dangling_ptr)]
        let range_property = 4usize as *const GUID;
        device
            .SetProperty(range_property, &mut range.diph)
            .map_err(error)?;
        device.Acquire().map_err(error)?;
    }
    Ok(())
}

fn xbox(slot: u32) -> RawInputState {
    let mut state = XINPUT_STATE::default();
    if unsafe { XInputGetState(slot, &mut state) } != 0 {
        return RawInputState::default();
    }
    decode_xinput_pad(&state.Gamepad)
}

fn decode_xinput_pad(pad: &XINPUT_GAMEPAD) -> RawInputState {
    let mut result = RawInputState {
        connected: true,
        ..Default::default()
    };
    for (index, mask) in [
        0x1000, 0x2000, 0x4000, 0x8000, 0x0100, 0x0200, 0x0020, 0x0010, 0x0040, 0x0080,
    ]
    .into_iter()
    .enumerate()
    {
        result.buttons[index] = pad.wButtons.0 & mask != 0;
    }
    result.axes = [
        normalize_thumb(pad.sThumbLX),
        -normalize_thumb(pad.sThumbLY),
        normalize_thumb(pad.sThumbRX),
        -normalize_thumb(pad.sThumbRY),
        normalize_signed(i32::from(pad.bLeftTrigger), 0, 255),
        normalize_signed(i32::from(pad.bRightTrigger), 0, 255),
        0.0,
        0.0,
    ];
    let (x, y) = (
        (i32::from(pad.wButtons.0 & 8 != 0) - i32::from(pad.wButtons.0 & 4 != 0)),
        (i32::from(pad.wButtons.0 & 2 != 0) - i32::from(pad.wButtons.0 & 1 != 0)),
    );
    result.hats[0] = match (x, y) {
        (0, -1) => Some(0),
        (1, -1) => Some(4500),
        (1, 0) => Some(9000),
        (1, 1) => Some(13500),
        (0, 1) => Some(18000),
        (-1, 1) => Some(22500),
        (-1, 0) => Some(27000),
        (-1, -1) => Some(31500),
        _ => None,
    };
    result
}

/// Every Raw Input device interface path, upper-cased.
fn raw_input_names() -> Vec<String> {
    unsafe {
        let mut count = 0;
        let size = size_of::<RAWINPUTDEVICELIST>() as u32;
        if GetRawInputDeviceList(None, &mut count, size) == u32::MAX {
            return Vec::new();
        }
        let mut list = vec![RAWINPUTDEVICELIST::default(); count as usize];
        let received = GetRawInputDeviceList(Some(list.as_mut_ptr()), &mut count, size);
        if received == u32::MAX {
            return Vec::new();
        }
        let mut products = Vec::new();
        for device in list.iter().take(received as usize) {
            let mut len = 0;
            if GetRawInputDeviceInfoW(Some(device.hDevice), RIDI_DEVICENAME, None, &mut len)
                == u32::MAX
                || len == 0
            {
                continue;
            }
            let mut name = vec![0u16; len as usize];
            if GetRawInputDeviceInfoW(
                Some(device.hDevice),
                RIDI_DEVICENAME,
                Some(name.as_mut_ptr().cast()),
                &mut len,
            ) == u32::MAX
            {
                continue;
            }
            products.push(
                String::from_utf16_lossy(&name)
                    .trim_end_matches('\0')
                    .to_ascii_uppercase(),
            );
        }
        products
    }
}
fn xinput_products() -> Vec<(u16, u16)> {
    raw_input_names()
        .iter()
        .filter(|name| name.contains("IG_"))
        .filter_map(|name| Some((hex_field(name, "VID_")?, hex_field(name, "PID_")?)))
        .collect()
}

/// Send the all-clear report 0x02 to every USB DualSense, so its actuators
/// follow the audio haptics again. Returns how many pads accepted it.
pub fn arm_dualsense_haptics() -> Result<usize, InputError> {
    let mut armed = 0;
    let mut last_error = None;
    for name in raw_input_names() {
        let sony = hex_field(&name, "VID_") == Some(0x054c)
            && matches!(hex_field(&name, "PID_"), Some(0x0ce6 | 0x0df2));
        if !sony {
            continue;
        }
        let mut motors = NativeMotors::default();
        match motors.open_hid(&name, DeviceKind::DualSense) {
            Ok(hid) if hid.capability == MotorCapability::DualSenseUsb => {
                let report = crate::sony::dualsense_haptics_arm_report();
                match unsafe { WriteFile(hid.handle, Some(&report), None, None) } {
                    Ok(()) => armed += 1,
                    Err(e) => last_error = Some(format!("DualSense arm write failed: {e}")),
                }
            }
            // Other HID collections of the same pad, or a Bluetooth pad.
            Ok(_) => {}
            Err(e) => last_error = Some(e.0),
        }
    }
    match (armed, last_error) {
        (0, Some(error)) => Err(InputError(error)),
        (armed, _) => Ok(armed),
    }
}
fn hex_field(name: &str, prefix: &str) -> Option<u16> {
    let start = name.find(prefix)? + prefix.len();
    u16::from_str_radix(name.get(start..start + 4)?, 16).ok()
}

#[cfg(test)]
#[path = "../tests/unit/native/tests.rs"]
mod tests;

/// The endpoint carries the pad family so the transport can size its report.
fn hid_endpoint(path: &str, kind: DeviceKind) -> crate::motors::MotorEndpoint {
    let family = if kind == DeviceKind::DualSense {
        "ds5"
    } else {
        "ds4"
    };
    crate::motors::MotorEndpoint::Hid(format!("{family}|{path}"))
}
fn split_hid_endpoint(endpoint: &str) -> Result<(&str, DeviceKind), InputError> {
    match endpoint.split_once('|') {
        Some(("ds5", path)) => Ok((path, DeviceKind::DualSense)),
        Some(("ds4", path)) => Ok((path, DeviceKind::DualShock4)),
        _ => Err(InputError(
            "selected controller HID endpoint is malformed".into(),
        )),
    }
}
