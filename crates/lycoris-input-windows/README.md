# Native controller input

This crate owns the Windows API boundary. `InputManager::new(hwnd_as_usize)`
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
travel, reset on selection). Over USB the Pro Controller expects a host
handshake this crate doesn't send; wired input is not a validated claim.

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

Unsafe code is denied throughout the crate except the single private `native`
module. The public API exposes owned Rust values and an integer HWND boundary;
the caller retains its window. Native pointers and COM interfaces never escape.
Pure unit tests cover endpoint normalization, neutral hats, and Sony capability
gating. Physical Xbox/DS4/DualSense USB polling, duplicate exclusion, and reconnect
still require hardware verification; compilation alone does not establish it.
