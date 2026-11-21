//! Linux evdev gamepads (`/dev/input/event*`), for desktop Linux and the
//! Steam Deck's Desktop Mode.
//!
//! Every gamepad fills the same `RawInputState` slots `native.rs` produces on
//! Windows, so the app's profiles and default bindings carry over: Sony pads
//! and the Switch Pro Controller use the layout their DirectInput
//! counterparts have there, all others the XInput layout. Sony and Switch
//! drivers report buttons by position (`BTN_SOUTH` is the bottom face button);
//! xpad reports Xbox pads by label. The family follows
//! [`classify_device`]; any other pad with gamepad controls reads as XInput.
//!
//! Like the Apple module, nothing here starts a thread: discovery opens each
//! event node briefly, and only the selected pad is held open. Reads are
//! non-blocking, and `poll` drains the pending events into the pad's current
//! state. Rumble is a kernel force-feedback `FF_RUMBLE` effect.
//!
//! The process must be able to open the event nodes (the `input` group, or a
//! logind `uaccess` seat). Steam Input can grab or virtualise pads; quit
//! Steam or disable Steam Input for the app for raw access.
use super::*;
use std::{
    ffi::c_void,
    fs, io,
    mem::{MaybeUninit, size_of},
    os::{
        fd::{AsRawFd, OwnedFd, RawFd},
        unix::fs::OpenOptionsExt,
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

// Kernel constants (linux/input-event-codes.h, linux/input.h).
const EV_SYN: u16 = 0x00;
const EV_KEY: u16 = 0x01;
const EV_ABS: u16 = 0x03;
const EV_FF: u16 = 0x15;
const SYN_DROPPED: u16 = 3;
const FF_RUMBLE: u16 = 0x50;

const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const ABS_Z: u16 = 0x02;
const ABS_RX: u16 = 0x03;
const ABS_RY: u16 = 0x04;
const ABS_RZ: u16 = 0x05;
const ABS_GAS: u16 = 0x09;
const ABS_BRAKE: u16 = 0x0a;
const ABS_HAT0X: u16 = 0x10;
const ABS_HAT0Y: u16 = 0x11;

const BTN_SOUTH: u16 = 0x130;
const BTN_EAST: u16 = 0x131;
const BTN_NORTH: u16 = 0x133;
const BTN_WEST: u16 = 0x134;
const BTN_Z: u16 = 0x135;
const BTN_TL: u16 = 0x136;
const BTN_TR: u16 = 0x137;
const BTN_TL2: u16 = 0x138;
const BTN_TR2: u16 = 0x139;
const BTN_SELECT: u16 = 0x13a;
const BTN_START: u16 = 0x13b;
const BTN_MODE: u16 = 0x13c;
const BTN_THUMBL: u16 = 0x13d;
const BTN_THUMBR: u16 = 0x13e;
const BTN_DPAD_UP: u16 = 0x220;
const BTN_DPAD_DOWN: u16 = 0x221;
const BTN_DPAD_LEFT: u16 = 0x222;
const BTN_DPAD_RIGHT: u16 = 0x223;

/// Bitmask sizes: every key code below `KEY_MAX` (0x2ff), and `ABS_MAX` + 1.
const KEY_BYTES: usize = 0x300 / 8;
const ABS_BYTES: usize = 0x40 / 8;
const FF_BYTES: usize = 0x80 / 8;

/// The slot tables, in `RawInputState` order and named as in
/// `DeviceKind::button_name`.
///
/// XInput: A B X Y, LB RB, View, Menu, L3 R3. xpad names its buttons by their
/// labels (`BTN_X` is 0x133 and `BTN_Y` is 0x134), which are the compass
/// codes' values in the other order: X is `BTN_NORTH`'s code, Y `BTN_WEST`'s.
const XBOX: [u16; 10] = [
    BTN_SOUTH, BTN_EAST, BTN_NORTH, BTN_WEST, BTN_TL, BTN_TR, BTN_SELECT, BTN_START, BTN_THUMBL,
    BTN_THUMBR,
];
/// Sony: Square Cross Circle Triangle, L1 R1 L2 R2, Share, Options, L3 R3, PS.
/// The touchpad click and mute button are not on the gamepad's event node.
const SONY: [u16; 13] = [
    BTN_WEST, BTN_SOUTH, BTN_EAST, BTN_NORTH, BTN_TL, BTN_TR, BTN_TL2, BTN_TR2, BTN_SELECT,
    BTN_START, BTN_THUMBL, BTN_THUMBR, BTN_MODE,
];
/// Switch Pro: B A Y X, L R ZL ZR, Minus, Plus, stick clicks, Home, Capture.
const SWITCH: [u16; 14] = [
    BTN_SOUTH, BTN_EAST, BTN_WEST, BTN_NORTH, BTN_TL, BTN_TR, BTN_TL2, BTN_TR2, BTN_SELECT,
    BTN_START, BTN_THUMBL, BTN_THUMBR, BTN_MODE, BTN_Z,
];
const DPAD: [u16; 4] = [BTN_DPAD_UP, BTN_DPAD_DOWN, BTN_DPAD_LEFT, BTN_DPAD_RIGHT];

/// How long an effect plays before it is started again: the effects are
/// uploaded at their longest, 65 seconds.
const REPLAY: Duration = Duration::from_secs(30);

// ioctl request numbers. `_IOC` packs the direction, size, type ('E') and
// number the same way on x86 and ARM; other architectures differ.
const IOC_WRITE: u64 = 1;
const IOC_READ: u64 = 2;

fn ioc(direction: u64, number: u8, size: usize) -> libc::c_ulong {
    ((direction << 30) | ((size as u64) << 16) | (u64::from(b'E') << 8) | u64::from(number))
        as libc::c_ulong
}
fn eviocgid() -> libc::c_ulong {
    ioc(IOC_READ, 0x02, size_of::<InputId>())
}
fn eviocgname(len: usize) -> libc::c_ulong {
    ioc(IOC_READ, 0x06, len)
}
fn eviocgphys(len: usize) -> libc::c_ulong {
    ioc(IOC_READ, 0x07, len)
}
fn eviocguniq(len: usize) -> libc::c_ulong {
    ioc(IOC_READ, 0x08, len)
}
fn eviocgkey(len: usize) -> libc::c_ulong {
    ioc(IOC_READ, 0x18, len)
}
fn eviocgbit(event: u16, len: usize) -> libc::c_ulong {
    ioc(IOC_READ, 0x20 + event as u8, len)
}
fn eviocgabs(code: u16) -> libc::c_ulong {
    ioc(IOC_READ, 0x40 + code as u8, size_of::<AbsInfo>())
}
fn eviocsff() -> libc::c_ulong {
    ioc(IOC_WRITE, 0x80, size_of::<FfEffect>())
}
fn eviocrmff() -> libc::c_ulong {
    ioc(IOC_WRITE, 0x81, size_of::<libc::c_int>())
}

#[repr(C)]
#[derive(Default)]
struct InputId {
    bustype: u16,
    vendor: u16,
    product: u16,
    version: u16,
}

#[repr(C)]
struct InputEvent {
    sec: libc::time_t,
    usec: libc::suseconds_t,
    type_: u16,
    code: u16,
    value: i32,
}

#[repr(C)]
#[derive(Default)]
struct AbsInfo {
    value: i32,
    minimum: i32,
    maximum: i32,
    fuzz: i32,
    flat: i32,
    resolution: i32,
}

/// `struct ff_effect`, with the union's widest member (`ff_periodic_effect`,
/// which holds a pointer) so the size and alignment match the kernel's.
#[repr(C)]
struct FfEffect {
    kind: u16,
    id: i16,
    direction: u16,
    trigger_button: u16,
    trigger_interval: u16,
    replay_length: u16,
    replay_delay: u16,
    body: FfBody,
}
#[repr(C)]
union FfBody {
    rumble: FfRumble,
    periodic: FfPeriodic,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct FfRumble {
    strong: u16,
    weak: u16,
}
#[repr(C)]
#[derive(Clone, Copy)]
#[allow(dead_code)]
struct FfPeriodic {
    waveform: u16,
    period: u16,
    magnitude: i16,
    offset: i16,
    phase: u16,
    envelope: [u16; 4],
    custom_len: u32,
    custom_data: *mut i16,
}

/// One bound ABS axis: where its value goes and its reported range.
struct Binding {
    code: u16,
    slot: usize,
    min: i32,
    max: i32,
    /// The Switch Pro's sticks rest off the middle (the game's deadzone is
    /// smaller than the offset) and stop short of the rim, so each is measured
    /// from where it rested when the pad was opened, as `LooseSticks` does for
    /// the Switch 2 Pro, then stretched to the furthest it has travelled.
    recentre: bool,
    /// Where the stick rested at open, in `RawInputState` units.
    centre: f32,
}

/// Where a Switch Pro stick is taken to reach before it has shown more. The
/// kernel's calibration leaves the rim short of 1.0 (a full push reads about
/// 0.9), which the game takes for a walk where a run is meant.
const STICK_REACH: f32 = 0.85;

/// A stick within this of the middle when the pad is opened is at rest; any
/// further out is held, and keeps the true middle.
const MAX_CENTRE: f32 = 0.15;

fn centre_of(rest: f32) -> f32 {
    if rest.abs() <= MAX_CENTRE { rest } else { 0.0 }
}

/// `value` measured from `centre`, with each side stretched so the ends of the
/// travel stay at -1 and +1.
fn recentred(value: f32, centre: f32) -> f32 {
    let span = if value >= centre {
        1.0 - centre
    } else {
        1.0 + centre
    };
    ((value - centre) / span).clamp(-1.0, 1.0)
}

/// The pad's playing rumble effect.
struct Rumble {
    id: i16,
    /// Strong (low frequency) and weak (high frequency) magnitudes.
    levels: (u16, u16),
    started: Instant,
}

struct LinuxPad {
    info: DeviceInfo,
    /// The by-id link when there is one, so a saved selection finds the pad
    /// again after a reconnect; otherwise the event node.
    path: PathBuf,
    bindings: Vec<Binding>,
    /// Held only for the selected pad.
    fd: Option<OwnedFd>,
    state: RawInputState,
    /// The digital d-pad (up, down, left, right) and the hat axes' values.
    dpad: [bool; 4],
    hat: [i32; 2],
    /// The node advertises `FF_RUMBLE`.
    rumble_capable: bool,
    rumble: Option<Rumble>,
    /// How far the Switch Pro's sticks have travelled, per axis slot.
    reach: StickReach,
}

pub struct InputManager {
    /// Scans `/dev/input` on a worker, as on Windows: probing opens every
    /// event node, which the game thread must not do each second. Each answer
    /// is one `Found`.
    discovery: crate::discovery::Discovery<Found>,
    pads: Vec<LinuxPad>,
    selected: Option<String>,
    /// Bumped when the motor target changes, as on Windows.
    revision: u64,
    /// The permission error was already returned; refreshes are quiet until a
    /// node opens again, since the app refreshes every second.
    denial_reported: bool,
}

impl InputManager {
    /// No window handle is needed; the argument keeps the Windows signature.
    /// The first list can be empty while the worker finishes its first scan.
    pub fn new(_window_handle: usize) -> Result<Self, InputError> {
        let discovery = crate::discovery::Discovery::spawn(
            || Ok(()),
            |_: &mut ()| discover().map(|found| vec![found]),
        )?;
        Ok(Self {
            discovery,
            pads: Vec::new(),
            selected: None,
            revision: 0,
            denial_reported: false,
        })
    }
    /// Evdev reports whatever app is in front; the app decides whether to use
    /// what it reads.
    pub fn set_background_input(&mut self, _: bool) {}
    pub fn refresh_devices(&mut self) -> Result<Vec<DeviceInfo>, InputError> {
        // The cached list until the worker has a new scan.
        let Some(found) = self
            .discovery
            .refresh()?
            .and_then(|found| found.into_iter().next())
        else {
            return Ok(self.pads.iter().map(|pad| pad.info.clone()).collect());
        };
        let held = self.selected_pad().is_some();
        let Found { mut pads, denied } = found;
        // The open node, its state and its effect carry over to the new list,
        // unless the pad came back on a different node: the old handle is
        // dead, and the next poll opens the new one.
        for pad in &mut pads {
            if let Some(old) = self
                .pads
                .iter_mut()
                .find(|old| old.info.id == pad.info.id && old.path == pad.path)
            {
                pad.fd = old.fd.take();
                // Keeps each stick's rest, taken when the pad was opened.
                pad.bindings = std::mem::take(&mut old.bindings);
                pad.state = std::mem::take(&mut old.state);
                pad.dpad = old.dpad;
                pad.hat = old.hat;
                pad.rumble = old.rumble.take();
                pad.reach = old.reach.clone();
            }
        }
        self.pads = pads;
        if held && self.selected_pad().is_none() {
            self.revision += 1;
        }
        match denied {
            Some(error) if !self.denial_reported => {
                self.denial_reported = true;
                return Err(error);
            }
            Some(_) => {}
            None => self.denial_reported = false,
        }
        Ok(self.pads.iter().map(|pad| pad.info.clone()).collect())
    }
    /// An absent ID is kept and reads neutral until it reconnects.
    pub fn select_device(&mut self, id: Option<String>) -> Result<(), InputError> {
        if self.selected == id {
            return Ok(());
        }
        if let Some(previous) = self.selected_pad_mut() {
            close(previous);
        }
        self.selected = id;
        self.revision += 1;
        match self.selected_pad_mut() {
            Some(pad) => open_pad(pad),
            None => Ok(()),
        }
    }
    fn selected_pad(&self) -> Option<&LinuxPad> {
        let id = self.selected.as_deref()?;
        self.pads.iter().find(|pad| pad.info.id == id)
    }
    fn selected_pad_mut(&mut self) -> Option<&mut LinuxPad> {
        let id = self.selected.as_deref()?;
        self.pads.iter_mut().find(|pad| pad.info.id == id)
    }
    pub fn selected_device(&self) -> Option<&str> {
        self.selected.as_deref()
    }
    pub fn poll(&mut self) -> RawInputState {
        let Some(pad) = self.selected_pad_mut() else {
            return RawInputState::default();
        };
        if open_pad(pad).is_err() {
            return RawInputState::default();
        }
        drain(pad)
    }
    pub fn motor_capability(&self) -> MotorCapability {
        match self.selected_pad() {
            Some(pad) if pad.rumble_capable => MotorCapability::XInputTwoMotor,
            _ => MotorCapability::Unsupported,
        }
    }
    pub fn motor_endpoint_revision(&self) -> u64 {
        self.revision
    }
    pub fn set_motors(&mut self, output: MotorOutput) -> Result<(), InputError> {
        let Some(pad) = self.selected_pad_mut() else {
            return Ok(());
        };
        if output == MotorOutput::ZERO {
            stop(pad);
            return Ok(());
        }
        if !pad.rumble_capable {
            return Err(InputError(
                "selected controller does not support force feedback".into(),
            ));
        }
        let levels = (output.low_frequency, output.high_frequency);
        if pad
            .rumble
            .as_ref()
            .is_some_and(|r| r.levels == levels && r.started.elapsed() < REPLAY)
        {
            return Ok(());
        }
        open_pad(pad)?;
        let Some(fd) = pad.fd.as_ref().map(AsRawFd::as_raw_fd) else {
            return Ok(());
        };
        // Uploading over the playing effect's ID changes it in place.
        let id = pad.rumble.as_ref().map_or(-1, |r| r.id);
        match play_rumble(fd, id, levels) {
            Ok(id) => {
                pad.rumble = Some(Rumble {
                    id,
                    levels,
                    started: Instant::now(),
                });
                Ok(())
            }
            Err(e) => {
                pad.rumble = None;
                Err(InputError(format!(
                    "selected controller force feedback failed: {e}"
                )))
            }
        }
    }
    pub fn stop_motors(&mut self) -> Result<(), InputError> {
        if let Some(pad) = self.selected_pad_mut() {
            stop(pad);
        }
        Ok(())
    }
    pub fn set_hid_rumble(&mut self, _: bool) {}
}

/// What a scan of `/dev/input` found.
struct Found {
    /// The connected gamepads, in ID order.
    pads: Vec<LinuxPad>,
    /// Set when no event node would open for lack of permission, which looks
    /// exactly like no controller being connected.
    denied: Option<InputError>,
}

/// Scan the event nodes. Nodes that will not open for another reason (just
/// unplugged) and everything that is not a gamepad are skipped.
fn discover() -> Result<Found, InputError> {
    let entries = match fs::read_dir("/dev/input") {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(Found {
                pads: Vec::new(),
                denied: None,
            });
        }
        Err(e) => return Err(InputError(format!("cannot list /dev/input: {e}"))),
    };
    let links = by_id_links();
    let mut pads = Vec::new();
    let mut opened = 0;
    let mut refused = None;
    for entry in entries.flatten() {
        if !entry.file_name().to_string_lossy().starts_with("event") {
            continue;
        }
        let path = links
            .iter()
            .find(|(target, _)| *target == entry.file_name())
            .map_or_else(|| entry.path(), |(_, link)| link.clone());
        match probe(&path) {
            Ok(pad) => {
                opened += 1;
                pads.extend(pad);
            }
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                refused.get_or_insert(path);
            }
            Err(_) => {}
        }
    }
    number_duplicates(&mut pads);
    pads.sort_by(|a, b| a.info.id.cmp(&b.info.id));
    Ok(Found {
        pads,
        denied: permission_error(opened, refused.as_deref()),
    })
}

/// The error for a scan where nothing opened and something was refused. A
/// session that can open some nodes (a `uaccess` seat opens only the pads)
/// has no complaint.
fn permission_error(opened: usize, refused: Option<&Path>) -> Option<InputError> {
    let refused = refused.filter(|_| opened == 0)?;
    Some(InputError(format!(
        "no permission to open {}: add your user to the `input` group and log in again",
        refused.display()
    )))
}

/// The `/dev/input/by-id` links, each with the event node it points at.
fn by_id_links() -> Vec<(std::ffi::OsString, PathBuf)> {
    let Ok(dir) = fs::read_dir("/dev/input/by-id") else {
        return Vec::new();
    };
    dir.flatten()
        .filter_map(|entry| {
            let target = fs::read_link(entry.path()).ok()?;
            Some((target.file_name()?.to_owned(), entry.path()))
        })
        .collect()
}

fn probe(path: &Path) -> io::Result<Option<LinuxPad>> {
    let fd = open(path, false)?;
    let raw = fd.as_raw_fd();
    let mut key_bits = [0u8; KEY_BYTES];
    let mut abs_bits = [0u8; ABS_BYTES];
    query_bytes(raw, eviocgbit(EV_KEY, KEY_BYTES), &mut key_bits)?;
    query_bytes(raw, eviocgbit(EV_ABS, ABS_BYTES), &mut abs_bits)?;
    let key = |code: u16| bit_test(&key_bits, code);
    let abs = |code: u16| bit_test(&abs_bits, code);
    // A gamepad has a face button and a left stick. This leaves out
    // joysticks, and a DualSense's touchpad and motion nodes.
    if !(key(BTN_SOUTH) && abs(ABS_X) && abs(ABS_Y)) {
        return Ok(None);
    }
    let mut ff_bits = [0u8; FF_BYTES];
    // A pad without force feedback has no EV_FF bits to read.
    let _ = query_bytes(raw, eviocgbit(EV_FF, FF_BYTES), &mut ff_bits);
    let rumble_capable = bit_test(&ff_bits, FF_RUMBLE);

    let mut id = InputId::default();
    ioctl(raw, eviocgid(), &mut id)?;
    let mut name = [0u8; 256];
    let name = match query_bytes(raw, eviocgname(name.len()), &mut name) {
        Ok(()) => {
            String::from_utf8_lossy(name.split(|&b| b == 0).next().unwrap_or_default()).into_owned()
        }
        Err(_) => String::new(),
    };

    let sticks = [ABS_X, ABS_Y, ABS_Z, ABS_RX, ABS_RY, ABS_RZ];
    let axes = sticks.iter().filter(|&&code| abs(code)).count();
    let buttons = SWITCH.iter().filter(|&&code| key(code)).count();
    let has_hat = abs(ABS_HAT0X) || abs(ABS_HAT0Y) || key(BTN_DPAD_UP) || key(BTN_DPAD_DOWN);
    let kind = match classify_device(id.vendor, id.product, axes, buttons, usize::from(has_hat)) {
        DeviceKind::Generic => DeviceKind::Xbox,
        kind => kind,
    };
    let unique = text_property(raw, eviocguniq, 64);
    let phys = text_property(raw, eviocgphys, 128);
    let name = if name.is_empty() {
        kind.friendly_name().to_owned()
    } else {
        name
    };

    // With a right stick on RX/RY the triggers are Z/RZ, as on Xbox and Sony
    // pads; without one, Z/RZ are the right stick and the triggers are
    // BRAKE/GAS.
    let (right, triggers) = if abs(ABS_RX) && abs(ABS_RY) {
        ((ABS_RX, ABS_RY), (ABS_Z, ABS_RZ))
    } else {
        ((ABS_Z, ABS_RZ), (ABS_BRAKE, ABS_GAS))
    };
    let sources = [ABS_X, ABS_Y, right.0, right.1, triggers.0, triggers.1];
    let bindings: Vec<Binding> = sources
        .into_iter()
        .zip(axis_slots(kind))
        .filter_map(|(code, slot)| {
            let slot = slot?;
            if !abs(code) {
                return None;
            }
            let mut info = AbsInfo::default();
            ioctl(raw, eviocgabs(code), &mut info).ok()?;
            Some(Binding {
                code,
                slot,
                min: info.minimum,
                max: info.maximum,
                // The Switch Pro has no analog triggers: every axis is a stick.
                recentre: kind == DeviceKind::SwitchPro,
                centre: 0.0,
            })
        })
        .collect();

    let mut available_axes: Vec<usize> = bindings.iter().map(|b| b.slot).collect();
    available_axes.sort_unstable();
    let mut available_buttons: Vec<usize> = layout(kind)
        .iter()
        .enumerate()
        .filter(|&(_, &code)| key(code))
        .map(|(slot, _)| slot)
        .collect();
    available_buttons.sort_unstable();
    let available_hats = if has_hat { vec![0] } else { Vec::new() };

    Ok(Some(LinuxPad {
        info: DeviceInfo {
            id: stable_id(id.vendor, id.product, &unique, &phys, path),
            name,
            kind,
            vendor_id: Some(id.vendor),
            product_id: Some(id.product),
            axis_count: available_axes.len(),
            button_count: available_buttons.len(),
            hat_count: available_hats.len(),
            available_axes,
            available_buttons,
            available_hats,
        },
        path: path.to_path_buf(),
        bindings,
        fd: None,
        state: RawInputState::default(),
        dpad: [false; 4],
        hat: [0; 2],
        rumble_capable,
        rumble: None,
        reach: StickReach::starting_at(STICK_REACH),
    }))
}

/// A string property of the node (`EVIOCGUNIQ`, `EVIOCGPHYS`), empty when the
/// driver has none.
fn text_property(fd: RawFd, request: fn(usize) -> libc::c_ulong, len: usize) -> String {
    let mut text = vec![0u8; len];
    match query_bytes(fd, request(len), &mut text) {
        Ok(()) => String::from_utf8_lossy(text.split(|&b| b == 0).next().unwrap_or_default())
            .trim()
            .to_ascii_lowercase(),
        Err(_) => String::new(),
    }
}

/// An ID that survives the pad reconnecting, when the kernel numbers its node
/// afresh. The vendor and product come first, then whatever tells two pads of
/// one model apart: the pad's own unique ID (a Bluetooth address), else the
/// physical port it hangs off, else (nothing else is known) the node itself.
/// A pad moved to another USB port is a new ID.
fn stable_id(vendor: u16, product: u16, unique: &str, phys: &str, path: &Path) -> String {
    let place = if !unique.is_empty() {
        unique.to_owned()
    } else if !phys.is_empty() {
        phys.to_owned()
    } else {
        path.display().to_string()
    };
    format!("evdev:{vendor:04x}:{product:04x}:{place}")
}

/// Two pads that would share an ID (identical pads with no unique ID or port
/// of their own) get `#2`, `#3`... in node order, so each stays selectable.
fn number_duplicates(pads: &mut [LinuxPad]) {
    pads.sort_by(|a, b| a.path.cmp(&b.path));
    let mut seen: Vec<(String, usize)> = Vec::new();
    for pad in pads.iter_mut() {
        match seen.iter_mut().find(|(id, _)| *id == pad.info.id) {
            Some((_, count)) => {
                *count += 1;
                pad.info.id = format!("{}#{count}", pad.info.id);
            }
            None => seen.push((pad.info.id.clone(), 1)),
        }
    }
}

/// The key codes in `RawInputState` button order.
fn layout(kind: DeviceKind) -> &'static [u16] {
    match kind {
        DeviceKind::DualShock4 | DeviceKind::DualSense => &SONY,
        DeviceKind::SwitchPro => &SWITCH,
        _ => &XBOX,
    }
}

fn button_slot(kind: DeviceKind, code: u16) -> Option<usize> {
    layout(kind).iter().position(|&known| known == code)
}

/// The `RawInputState` axis slots for left X, left Y, right X, right Y, left
/// trigger and right trigger; `None` where the layout has no such control.
/// Sony's triggers sit in 3 and 4, with the right stick's vertical in 5.
fn axis_slots(kind: DeviceKind) -> [Option<usize>; 6] {
    match kind {
        DeviceKind::DualShock4 | DeviceKind::DualSense => {
            [Some(0), Some(1), Some(2), Some(5), Some(3), Some(4)]
        }
        DeviceKind::SwitchPro => [Some(0), Some(1), Some(3), Some(4), None, None],
        _ => [Some(0), Some(1), Some(2), Some(3), Some(4), Some(5)],
    }
}

/// Open the node non-blocking. Write access is only for force feedback.
fn open(path: &Path, write: bool) -> io::Result<OwnedFd> {
    fs::OpenOptions::new()
        .read(true)
        .write(write)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .map(OwnedFd::from)
}

/// Open the selected pad and read what is held right now; events only report
/// changes.
fn open_pad(pad: &mut LinuxPad) -> Result<(), InputError> {
    if pad.fd.is_some() {
        return Ok(());
    }
    let fd = open(&pad.path, true)
        .or_else(|_| open(&pad.path, false))
        .map_err(|e| {
            InputError(format!(
                "selected controller open failed: {}: {e}",
                pad.path.display()
            ))
        })?;
    pad.state = RawInputState {
        connected: true,
        ..RawInputState::default()
    };
    pad.dpad = [false; 4];
    pad.hat = [0; 2];
    pad.rumble = None;
    pad.reach = StickReach::starting_at(STICK_REACH);
    sync(pad, fd.as_raw_fd(), true);
    pad.fd = Some(fd);
    Ok(())
}

/// Release the node; the kernel erases its effects with it.
fn close(pad: &mut LinuxPad) {
    pad.fd = None;
    pad.rumble = None;
    pad.state = RawInputState::default();
}

/// Read the pad's current axes, hat and keys, and refresh the axis ranges.
/// `opened` also takes each off-centre stick's rest from this reading; a
/// resync after dropped events keeps the rest it has.
fn sync(pad: &mut LinuxPad, fd: RawFd, opened: bool) {
    for index in 0..pad.bindings.len() {
        let code = pad.bindings[index].code;
        let mut info = AbsInfo::default();
        if ioctl(fd, eviocgabs(code), &mut info).is_ok() {
            pad.bindings[index].min = info.minimum;
            pad.bindings[index].max = info.maximum;
            if opened && pad.bindings[index].recentre {
                let rest = normalize_signed(info.value, info.minimum, info.maximum);
                pad.bindings[index].centre = centre_of(rest);
            }
            apply_abs(pad, code, info.value);
        }
    }
    for code in [ABS_HAT0X, ABS_HAT0Y] {
        let mut info = AbsInfo::default();
        if !pad.info.available_hats.is_empty() && ioctl(fd, eviocgabs(code), &mut info).is_ok() {
            apply_abs(pad, code, info.value);
        }
    }
    let mut keys = [0u8; KEY_BYTES];
    if query_bytes(fd, eviocgkey(KEY_BYTES), &mut keys).is_ok() {
        for &code in layout(pad.info.kind).iter().chain(&DPAD) {
            apply_key(pad, code, bit_test(&keys, code));
        }
    }
}

/// Apply every pending event. A node that errors is gone: neutral until the
/// next poll reopens it.
fn drain(pad: &mut LinuxPad) -> RawInputState {
    let Some(fd) = pad.fd.as_ref().map(AsRawFd::as_raw_fd) else {
        return RawInputState::default();
    };
    loop {
        match read_event(fd) {
            Ok(Some(event)) => match event.type_ {
                EV_KEY => apply_key(pad, event.code, event.value != 0),
                EV_ABS => apply_abs(pad, event.code, event.value),
                // The kernel's queue overflowed: what follows is stale.
                EV_SYN if event.code == SYN_DROPPED => sync(pad, fd, false),
                _ => {}
            },
            Ok(None) => break,
            Err(_) => {
                close(pad);
                return RawInputState::default();
            }
        }
    }
    pad.state.clone()
}

fn read_event(fd: RawFd) -> io::Result<Option<InputEvent>> {
    let mut event = MaybeUninit::<InputEvent>::uninit();
    loop {
        // SAFETY: reads at most one event's bytes into `event`.
        let read = unsafe { libc::read(fd, event.as_mut_ptr().cast(), size_of::<InputEvent>()) };
        if read < 0 {
            let error = io::Error::last_os_error();
            match error.kind() {
                io::ErrorKind::Interrupted => continue,
                io::ErrorKind::WouldBlock => return Ok(None),
                _ => return Err(error),
            }
        }
        if read == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if read as usize != size_of::<InputEvent>() {
            return Ok(None);
        }
        // SAFETY: the kernel wrote a whole event.
        return Ok(Some(unsafe { event.assume_init() }));
    }
}

fn apply_key(pad: &mut LinuxPad, code: u16, pressed: bool) {
    if let Some(direction) = DPAD.iter().position(|&known| known == code) {
        pad.dpad[direction] = pressed;
        pad.state.hats[0] = current_hat(pad);
    } else if let Some(slot) = button_slot(pad.info.kind, code) {
        pad.state.buttons[slot] = pressed;
    }
}

fn apply_abs(pad: &mut LinuxPad, code: u16, value: i32) {
    if code == ABS_HAT0X || code == ABS_HAT0Y {
        pad.hat[usize::from(code == ABS_HAT0Y)] = value;
        pad.state.hats[0] = current_hat(pad);
    } else if let Some(bound) = pad.bindings.iter().find(|bound| bound.code == code) {
        // evdev's Y is already down-positive (up reports the minimum), as
        // `RawInputState` is, and triggers rest at their minimum, which is -1.
        let value = normalize_signed(value, bound.min, bound.max);
        pad.state.axes[bound.slot] = if bound.recentre {
            pad.reach
                .stretch(bound.slot, recentred(value, bound.centre))
        } else {
            value
        };
    }
}

/// The digital d-pad and the hat axes (up-negative) agree on one hat.
fn current_hat(pad: &LinuxPad) -> Option<u16> {
    let [up, down, left, right] = pad.dpad;
    hat_angle(
        i32::from(right) - i32::from(left) + pad.hat[0].signum(),
        i32::from(up) - i32::from(down) - pad.hat[1].signum(),
    )
}

/// Clockwise hundredths of a degree from up; `None` when centred.
fn hat_angle(right: i32, up: i32) -> Option<u16> {
    match (right.clamp(-1, 1), up.clamp(-1, 1)) {
        (0, 1) => Some(0),
        (1, 1) => Some(4500),
        (1, 0) => Some(9000),
        (1, -1) => Some(13500),
        (0, -1) => Some(18000),
        (-1, -1) => Some(22500),
        (-1, 0) => Some(27000),
        (-1, 1) => Some(31500),
        _ => None,
    }
}

/// Upload the rumble effect (`id` -1 for a new one) and start it. Returns the
/// effect's ID.
fn play_rumble(fd: RawFd, id: i16, (strong, weak): (u16, u16)) -> io::Result<i16> {
    // SAFETY: all-zero bytes are a valid `ff_effect` (a null `custom_data`).
    let mut effect: FfEffect = unsafe { std::mem::zeroed() };
    effect.kind = FF_RUMBLE;
    effect.id = id;
    effect.replay_length = u16::MAX;
    effect.body.rumble = FfRumble { strong, weak };
    ioctl(fd, eviocsff(), &mut effect)?;
    let event = InputEvent {
        sec: 0,
        usec: 0,
        type_: EV_FF,
        code: effect.id as u16,
        value: 1,
    };
    // SAFETY: writes the bytes of one plain `repr(C)` event.
    let written = unsafe {
        libc::write(
            fd,
            (&event as *const InputEvent).cast(),
            size_of::<InputEvent>(),
        )
    };
    if written == size_of::<InputEvent>() as isize {
        Ok(effect.id)
    } else {
        let error = io::Error::last_os_error();
        // The caller forgets the effect on an error, so a failed start (a
        // node opened read-only refuses the write) must not leave it uploaded:
        // every retry would take another of the device's slots.
        erase(fd, effect.id);
        Err(error)
    }
}

/// Remove an uploaded effect, which stops it if it is playing.
fn erase(fd: RawFd, id: i16) {
    // SAFETY: `EVIOCRMFF` takes the effect ID by value.
    let _ = unsafe { libc::ioctl(fd, eviocrmff() as _, libc::c_int::from(id)) };
}

/// Erase the pad's playing effect, which stops it.
fn stop(pad: &mut LinuxPad) {
    if let (Some(rumble), Some(fd)) = (pad.rumble.take(), pad.fd.as_ref()) {
        erase(fd.as_raw_fd(), rumble.id);
    }
}

/// `ioctl` with a `repr(C)` struct the request's size describes.
fn ioctl<T>(fd: RawFd, request: libc::c_ulong, value: &mut T) -> io::Result<()> {
    // SAFETY: `value` is live, writable and as large as the request encodes.
    let status = unsafe { libc::ioctl(fd, request as _, (value as *mut T).cast::<c_void>()) };
    if status < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// `ioctl` into a byte buffer whose length the request encodes.
fn query_bytes(fd: RawFd, request: libc::c_ulong, buffer: &mut [u8]) -> io::Result<()> {
    // SAFETY: the request's length is `buffer.len()`.
    let status = unsafe { libc::ioctl(fd, request as _, buffer.as_mut_ptr().cast::<c_void>()) };
    if status < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn bit_test(bits: &[u8], bit: u16) -> bool {
    bits.get(usize::from(bit) / 8)
        .is_some_and(|byte| byte & (1u8 << (bit % 8)) != 0)
}

#[cfg(test)]
#[path = "../tests/unit/linux/tests.rs"]
mod tests;
