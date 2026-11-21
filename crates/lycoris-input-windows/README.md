# Native controller input

This crate owns the native controller boundary: DirectInput, XInput and HID on
Windows (`native`, `switch1`, `switch2`), GameController on macOS and iOS
(`apple`), evdev on Linux (`linux`). Every backend exposes the same
`InputManager` and `RawInputState`; the notes below are Windows unless a
section says otherwise, and "Linux (evdev)" covers that backend.

On Windows, `InputManager::new(hwnd_as_usize)`
creates DirectInput 8 and starts background discovery. Call
`refresh_devices` periodically for USB hotplug; it returns the latest cached
list immediately and coalesces a new discovery request. Its initial list can
be empty while the first worker enumeration finishes. Select a returned device ID
explicitly with `select_device(Some(id))`, or disable controller input with
`select_device(None)`. `poll` samples exactly that selection. Disconnection
returns `RawInputState::default()` immediately; the selected ID remains saved
and can reconnect after discovery. A different controller is never selected
automatically. XInput slot IDs follow the Windows slot, which Windows may reuse.
Selecting a currently absent ID releases the previous device immediately and
retains the chosen ID with neutral readings until rediscovery.

DirectInput uses real `IDirectInput8W` / `IDirectInputDevice8W` calls, device
capabilities, a copied `DIJOYSTATE2` position format, range 0–65535, nonexclusive
background acquisition, polling, and reacquisition. RawInput `IG_` interface
paths exclude XInput duplicates; exact DirectInput interface paths take
precedence over the VID/PID fallback. XInput supports its four native slots.

Discovery runs on a separate named worker with its own DirectInput interface
and temporary unselected devices. Bounded request/result mailboxes carry only
owned names, capability indices, GUID values, and slot numbers. No COM pointer
crosses threads, and no unsafe Send implementation is used. The caller retains
ownership of its selected device and polling interface. Slow discovery cannot
block selected polling or the UI refresh call. Dropping the mailbox closes its
channels so the worker exits after any current driver call; shutdown does not
wait on that call.

Raw axes use [-1,1] with down-positive Y. Triggers rest at -1. Buttons are
individual boolean controls, independent of the engine's PS2 button masks.
Hats use clockwise angles in hundredths of a degree, with `None` for neutral.
Dead zones, inversion, trigger interpretation, and PS2 remapping belong in the
app profile layer so raw controls remain visible for configuration. The app
gives every attached controller a starting map: recognized kinds by their own
layout, any other pad by the common DirectInput order (buttons 0–11 as Square,
Cross, Circle, Triangle, L1, R1, L2, R2, Select, Start, L3, R3; the first hat as
the D-pad; X/Y and then Z/Rz or Rx/Ry as the sticks).
`DeviceInfo.available_axes`, `available_buttons`, and `available_hats` are the
exact indices present in these arrays. Counts are summaries, not dense prefixes.
DirectInput object enumeration identifies axes by standard GUID and buttons/hats
by instance; absent controls stay neutral even if Windows fills unused offsets.

| Device | Axes 0–5 | Buttons |
|---|---|---|
| Xbox / XInput | LX, LY, RX, RY, LT, RT | A, B, X, Y, LB, RB, Back, Start, L3, R3 |
| Sony / DirectInput | LX, LY, RX, LT, RT, RY | Square, Cross, Circle, Triangle, L1, R1, L2, R2, Share/Create, Options, L3, R3 |
| Switch Pro / DirectInput | LX, LY, then RX, RY as Rx/Ry or Z/Rz | B, A, Y, X, L, R, ZL, ZR, Minus, Plus, L Stick, R Stick, Home, Capture |
| Switch Pro / USB HID reports | LX, LY, –, RX, RY | B, A, Y, X, L, R, ZL, ZR, Minus, Plus, L Stick, R Stick, Home, Capture |
| Switch 2 Pro / HID reports | LX, LY, –, RX, RY | B, A, Y, X, L, R, ZL, ZR, Minus, Plus, L Stick, R Stick, Home, Capture, C, GR, GL |
| Generic / DirectInput | X, Y, Z, Rx, Ry, Rz (then two sliders) | DirectInput button instances 0–127 |

Sony automatic profiles require vendor 054c, DS4 products 05c4/09cc or DualSense
products 0ce6/0df2, at least six axes, twelve buttons, and one hat. Unknown
products or incomplete capabilities remain generic. Sony recognition also
requires all six specific axis slots, twelve button slots, and hat zero to exist.
The intended supported
transport for Sony controllers is USB; Bluetooth is not a validated claim.

The Switch Pro kind requires vendor 057e, product 2009, exactly four axes (X, Y
and one right-stick pair), twelve buttons, and hat zero. It is read through
Windows' own HID driver over Bluetooth, whose stick values don't reach full
travel, so its sticks stretch each half to the furthest value seen (from half
travel, reset on selection). Over USB it is not read through DirectInput; see
below.

The USB Pro Controller (057e:2009) reports nothing useful until the host
handshakes with it, which Windows never does. Discovery runs the sequence from
`switch1` on each attached pad's HID interface (the one whose path contains
`vid_057e&pid_2009`; Bluetooth paths spell the ids `vid&0002057e_pid&2009` and
stay on DirectInput): output report 0x80 handshake, 3 Mbaud, handshake again
(each echoed by input report 0x81), then "HID only, no timeout" (never
answered), then subcommands selecting the standard full report 0x30 and
lighting player 1. The interface stays open while the pad is attached. A
pad already sending full reports (started by Steam, or by an earlier run) is
left alone, since a handshake would stop it, and a pad whose start-up failed
is retried after 30 s, not on every refresh: each attempt opens with a
handshake, which interrupts a pad that is sending input. A pad replugged on the
same path is started again, since the handle held for it no longer works. The pad's own
HID interface is then read with `switch2`'s overlapped `Reader` and decoded by
`read_switch1_pro` (reports 0x30 and 0x21; anything else, such as a late 0x81
echo, reads as attached but neutral). The DirectInput entry for the same pad is
dropped so it is listed once, as `hid:<path>`, with the same layout as the
Bluetooth Pro: axes 0, 1, 3, 4, buttons 0-13, hat 0. Its sticks are
uncalibrated: each axis is measured from its first resting report and
stretched from 0.7 travel (`LooseSticks`), the factory calibration in the
pad's flash is not read. Rumble, the IMU and Joy-Cons are not handled.

The Switch 2 Pro Controller (057e:2069, USB) is not read through DirectInput:
its HID descriptor only describes report 0x09, while the pad sends vendor
report 0x05. Discovery starts each attached pad with the start-up sequence on
its vendor interface (Windows binds WinUSB there from the pad's descriptors;
interface class `{6F13725E-EF0E-4FD3-AE5F-B2DE989EC825}`) and keeps that
interface open while the pad stays attached. When another program holds it
(Steam), that program has already started the pad. The selected pad's HID
interface is then read with overlapped reads, newest report kept, and decoded
by `read_switch2_pro`. Its sticks are uncalibrated: each axis is measured from
its first resting report and stretched from 0.7 travel (`LooseSticks`).
Bluetooth, Joy-Con 2 and the GameCube controller are not handled.

## Linux (evdev)

`InputManager::new` takes a window handle only to match the other backends; it
is ignored (the game passes 0). The backend reads `/dev/input/event*` directly
with plain `libc` ioctl, read and write calls, and uses no udev or SDL.
Discovery runs on a worker, like Windows': probing opens every event node, so
`refresh_devices` returns the cached list at once, can be empty until the first
scan finishes, and picks up each new scan as it arrives. Only the selected pad
is held open. A node counts as a gamepad
when it has `BTN_SOUTH` and `ABS_X`/`ABS_Y`, which leaves out joysticks,
keyboards and mice, and a DualSense's touchpad and motion nodes (and
hid-nintendo's separate IMU node). A pad that is still present keeps its open
node, state, stick centres and rumble effect across a refresh.

Device IDs are `evdev:<vendor>:<product>:<place>` and follow the pad, not the
kernel's `eventN` number, which changes whenever a pad reconnects. `<place>`
is the pad's own unique ID (`EVIOCGUNIQ`, a Bluetooth address) when it has
one, else the physical port it hangs off (`EVIOCGPHYS`, such as
`usb-0000:00:14.0-2/input0`), else the node path; a wired pad moved to another
USB port is a new ID. Identical pads with neither get `#2`, `#3`... in node
order. A pad that comes back on a new node
keeps its ID, drops the dead handle and is reopened on the next poll. An
absent selected ID reads neutral until it returns.

Permissions are the usual reason no controller appears. The nodes are
`root:input` mode 0660, so the user must be in the `input` group (or have a
logind `uaccess` seat ACL). When no node could be opened and at least one was
refused, `refresh_devices` returns once "no permission to open <path>: add your
user to the `input` group and log in again" as an `InputError`, then goes on
returning the (empty) list. Nodes that are merely not pads never cause an
error. Steam Input can grab or virtualise pads; quit Steam or turn off Steam
Input for the app for raw access.

The family follows `classify_device` (VID/PID plus counts, the same rule as
Windows) and fills the same slots as the table above: Sony pads in the Sony
order, the Switch Pro in its own, and every other pad, including unrecognised
ones, as XInput. Sony and Switch pads report buttons by position (`BTN_SOUTH`
is the bottom face button, as hid-playstation and hid-nintendo do); xpad
reports Xbox pads by label, so X is code 0x133 and Y 0x134. Axes are scaled from the range the kernel reports (`EVIOCGABS`) to
[-1, 1]; evdev's Y is already down-positive, so sticks are not inverted.
Triggers are `ABS_Z`/`ABS_RZ` when the pad has a right stick on
`ABS_RX`/`ABS_RY`; otherwise Z/RZ are the right stick and the triggers are
`ABS_BRAKE`/`ABS_GAS`. The hat is the d-pad, from `ABS_HAT0X/Y` or from
`BTN_DPAD_*` keys (hid-nintendo reports its d-pad as keys), merged when a pad
sends both. The Switch Pro's sticks rest slightly off the middle and stop
short of the rim (a full push reads about 0.9, which the game takes for a
walk): each axis takes its reading when the node is opened (when within 0.15
of the middle, as `LooseSticks` does) as its centre, rescales either side of
it, then stretches each half to the furthest it has travelled, starting from
0.85 and reset when the pad is opened, as `StickReach` does for the Windows
Bluetooth Pro. After a `SYN_DROPPED` the state is rebuilt from the kernel's
current values without moving the centres.

Reads are non-blocking; `poll` drains the node, applying `EV_KEY` and `EV_ABS`
events. A read error (the pad was unplugged) closes the node and returns
neutral state until discovery lists the pad again. Rumble is one `FF_RUMBLE`
effect uploaded to nodes that advertise it (`motor_capability` is then
`XInputTwoMotor`): strong and weak magnitudes are the low- and
high-frequency motors, an unchanged level is replayed every 30 s, and
`stop_motors` erases the effect, as does a failed start (a node opened
read-only refuses the write), so retries never use up the device's effect
slots. `set_hid_rumble` and
`set_background_input` do nothing here.

A Switch Pro over Bluetooth can be listed yet send nothing, and then no
backend can read it. `hid-nintendo` configures the pad with subcommands after
it connects; when the replies time out the pad can be left without its full
reports (`dmesg` shows `timeout waiting for input report` and
`joycon_enforce_subcmd_rate_strict: exceeded max attempts`). Reconnecting the
pad, reloading `hid_nintendo`, re-pairing it or using USB cleared it in
testing; it is a driver and radio state this crate does not control.

Tests cover the ioctl numbers, struct sizes (64-bit), the slot tables, d-pad
merging, axis scaling, the permission error, stick centring and stretching, a
refresh that never waits for the scan, and a pipe-backed `drain`.

Unsafe code is denied throughout the crate except the private `native`,
`switch1`, `switch2` and `linux` modules. The public API exposes owned Rust values and an integer HWND boundary;
the caller retains its window. Native pointers and COM interfaces never escape.
Pure unit tests cover endpoint normalization, neutral hats, Sony capability
gating, and the Switch Pro and Switch 2 Pro report decoders. Physical Xbox/DS4/DualSense USB polling, duplicate exclusion, and reconnect
still require hardware verification; compilation alone does not establish it.
