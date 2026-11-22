use super::*;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

/// A pad as discovery builds it for a typical gamepad: sticks on X/Y and
/// RX/RY, triggers on Z/RZ.
fn test_pad(kind: DeviceKind) -> LinuxPad {
    let sources = [
        (ABS_X, -32768, 32767),
        (ABS_Y, -32768, 32767),
        (ABS_RX, -32768, 32767),
        (ABS_RY, -32768, 32767),
        (ABS_Z, 0, 255),
        (ABS_RZ, 0, 255),
    ];
    let bindings = sources
        .into_iter()
        .zip(axis_slots(kind))
        .filter_map(|((code, min, max), slot)| {
            Some(Binding {
                code,
                slot: slot?,
                min,
                max,
                recentre: kind == DeviceKind::SwitchPro,
                centre: 0.0,
            })
        })
        .collect();
    LinuxPad {
        info: DeviceInfo {
            id: "evdev:test".into(),
            name: "Test".into(),
            kind,
            vendor_id: None,
            product_id: None,
            axis_count: 0,
            button_count: 0,
            hat_count: 1,
            available_axes: Vec::new(),
            available_buttons: Vec::new(),
            available_hats: vec![0],
        },
        path: PathBuf::from("/dev/input/event-test"),
        bindings,
        fd: None,
        state: RawInputState {
            connected: true,
            ..RawInputState::default()
        },
        dpad: [false; 4],
        hat: [0; 2],
        rumble_capable: false,
        rumble: None,
        reach: StickReach::starting_at(STICK_REACH),
    }
}

fn held(pad: &LinuxPad) -> Vec<usize> {
    (0..128).filter(|&i| pad.state.buttons[i]).collect()
}

#[test]
fn ioctl_numbers_match_the_kernel_headers() {
    assert_eq!(eviocgid(), 0x8008_4502);
    assert_eq!(eviocgname(256), 0x8100_4506);
    assert_eq!(eviocgphys(128), 0x8080_4507);
    assert_eq!(eviocguniq(64), 0x8040_4508);
    assert_eq!(eviocgkey(KEY_BYTES), 0x8060_4518);
    assert_eq!(eviocgbit(EV_KEY, KEY_BYTES), 0x8060_4521);
    assert_eq!(eviocgbit(EV_ABS, ABS_BYTES), 0x8008_4523);
    assert_eq!(eviocgabs(ABS_X), 0x8018_4540);
    assert_eq!(eviocgabs(ABS_HAT0Y), 0x8018_4551);
    assert_eq!(eviocrmff(), 0x4004_4581);
}

#[cfg(target_pointer_width = "64")]
#[test]
fn kernel_structs_have_their_64_bit_sizes() {
    assert_eq!(size_of::<InputEvent>(), 24);
    assert_eq!(size_of::<FfEffect>(), 48);
    assert_eq!(eviocsff(), 0x4030_4580);
}

#[test]
fn button_slots_follow_each_drivers_codes_and_are_named_by_the_device_kind() {
    for (kind, code, slot, name) in [
        (DeviceKind::Xbox, BTN_SOUTH, 0, "A"),
        (DeviceKind::Xbox, BTN_EAST, 1, "B"),
        // xpad's BTN_X is 0x133 and BTN_Y 0x134.
        (DeviceKind::Xbox, 0x133, 2, "X"),
        (DeviceKind::Xbox, 0x134, 3, "Y"),
        (DeviceKind::Xbox, BTN_SELECT, 6, "View / Back"),
        (DeviceKind::Xbox, BTN_START, 7, "Menu / Start"),
        (DeviceKind::Xbox, BTN_THUMBR, 9, "Right Stick Click"),
        (DeviceKind::DualSense, BTN_WEST, 0, "Square"),
        (DeviceKind::DualSense, BTN_SOUTH, 1, "Cross"),
        (DeviceKind::DualShock4, BTN_EAST, 2, "Circle"),
        (DeviceKind::DualShock4, BTN_NORTH, 3, "Triangle"),
        (DeviceKind::DualShock4, BTN_SELECT, 8, "Share"),
        (DeviceKind::DualSense, BTN_SELECT, 8, "Create"),
        (DeviceKind::DualSense, BTN_START, 9, "Options"),
        (DeviceKind::DualSense, BTN_MODE, 12, "PS"),
        (DeviceKind::SwitchPro, BTN_SOUTH, 0, "B"),
        (DeviceKind::SwitchPro, BTN_EAST, 1, "A"),
        (DeviceKind::SwitchPro, BTN_WEST, 2, "Y"),
        (DeviceKind::SwitchPro, BTN_NORTH, 3, "X"),
        (DeviceKind::SwitchPro, BTN_TR2, 7, "ZR"),
        (DeviceKind::SwitchPro, BTN_MODE, 12, "Home"),
        (DeviceKind::SwitchPro, BTN_Z, 13, "Capture"),
    ] {
        assert_eq!(button_slot(kind, code), Some(slot), "{name}");
        assert_eq!(kind.button_name(slot), Some(name));
    }
}

#[test]
fn every_layout_slot_is_named_and_every_code_appears_once() {
    for kind in [
        DeviceKind::Xbox,
        DeviceKind::DualShock4,
        DeviceKind::DualSense,
        DeviceKind::SwitchPro,
    ] {
        let table = layout(kind);
        for (slot, code) in table.iter().enumerate() {
            assert!(kind.button_name(slot).is_some());
            assert_eq!(table.iter().position(|other| other == code), Some(slot));
        }
    }
}

#[test]
fn unrecognised_kinds_read_as_xinput() {
    assert_eq!(layout(DeviceKind::Generic), layout(DeviceKind::Xbox));
    assert_eq!(
        axis_slots(DeviceKind::Generic),
        axis_slots(DeviceKind::Xbox)
    );
}

#[test]
fn axis_slots_agree_with_the_stick_and_trigger_names() {
    for kind in [
        DeviceKind::Xbox,
        DeviceKind::DualShock4,
        DeviceKind::DualSense,
        DeviceKind::SwitchPro,
    ] {
        let slots = axis_slots(kind);
        let stick = |role: usize| slots[role].and_then(|slot| kind.stick_axis(slot));
        assert_eq!(stick(0), Some((false, false)));
        assert_eq!(stick(1), Some((false, true)));
        assert_eq!(stick(2), Some((true, false)));
        assert_eq!(stick(3), Some((true, true)));
        let trigger = |role: usize| slots[role].and_then(|slot| kind.trigger_name(slot));
        match kind {
            DeviceKind::Xbox => assert_eq!((trigger(4), trigger(5)), (Some("LT"), Some("RT"))),
            DeviceKind::SwitchPro => assert_eq!((slots[4], slots[5]), (None, None)),
            _ => assert_eq!((trigger(4), trigger(5)), (Some("L2"), Some("R2"))),
        }
    }
}

#[test]
fn hat_angles_are_clockwise_from_up_and_clamp() {
    for (right, up, angle) in [
        (0, 1, Some(0)),
        (1, 1, Some(4500)),
        (1, 0, Some(9000)),
        (1, -1, Some(13500)),
        (0, -1, Some(18000)),
        (-1, -1, Some(22500)),
        (-1, 0, Some(27000)),
        (-1, 1, Some(31500)),
        (0, 0, None),
        (2, 0, Some(9000)),
        (-3, 5, Some(31500)),
    ] {
        assert_eq!(hat_angle(right, up), angle);
    }
}

#[test]
fn digital_dpad_and_hat_axes_share_one_hat() {
    let mut pad = test_pad(DeviceKind::SwitchPro);
    apply_key(&mut pad, BTN_DPAD_UP, true);
    assert_eq!(pad.state.hats[0], Some(0));
    apply_key(&mut pad, BTN_DPAD_RIGHT, true);
    assert_eq!(pad.state.hats[0], Some(4500));
    apply_key(&mut pad, BTN_DPAD_UP, false);
    apply_key(&mut pad, BTN_DPAD_RIGHT, false);
    assert_eq!(pad.state.hats[0], None);
    // The d-pad's keys are not buttons.
    assert!(held(&pad).is_empty());

    // The hat axes report up as -1.
    let mut pad = test_pad(DeviceKind::DualSense);
    apply_abs(&mut pad, ABS_HAT0Y, -1);
    assert_eq!(pad.state.hats[0], Some(0));
    apply_abs(&mut pad, ABS_HAT0X, -1);
    assert_eq!(pad.state.hats[0], Some(31500));
    apply_abs(&mut pad, ABS_HAT0Y, 1);
    assert_eq!(pad.state.hats[0], Some(22500));
    apply_abs(&mut pad, ABS_HAT0X, 0);
    apply_abs(&mut pad, ABS_HAT0Y, 0);
    assert_eq!(pad.state.hats[0], None);
}

#[test]
fn keys_land_in_the_slots_of_the_pads_kind() {
    let mut xbox = test_pad(DeviceKind::Xbox);
    apply_key(&mut xbox, 0x133, true);
    assert_eq!(held(&xbox), [2]);
    // XInput's layout has no slot for the guide button or digital triggers.
    apply_key(&mut xbox, BTN_MODE, true);
    apply_key(&mut xbox, BTN_TL2, true);
    assert_eq!(held(&xbox), [2]);
    apply_key(&mut xbox, 0x133, false);
    assert!(held(&xbox).is_empty());

    let mut sony = test_pad(DeviceKind::DualSense);
    apply_key(&mut sony, BTN_SOUTH, true);
    apply_key(&mut sony, BTN_MODE, true);
    apply_key(&mut sony, BTN_TR2, true);
    assert_eq!(held(&sony), [1, 7, 12]);

    let mut switch = test_pad(DeviceKind::SwitchPro);
    apply_key(&mut switch, BTN_SOUTH, true);
    apply_key(&mut switch, BTN_Z, true);
    assert_eq!(held(&switch), [0, 13]);
}

#[test]
fn xinput_sticks_are_down_positive_and_triggers_rest_at_minus_one() {
    let mut pad = test_pad(DeviceKind::Xbox);
    // evdev reports up as the minimum, as `RawInputState` does.
    apply_abs(&mut pad, ABS_Y, -32768);
    assert_eq!(pad.state.axes[1], -1.0);
    apply_abs(&mut pad, ABS_Y, 32767);
    assert_eq!(pad.state.axes[1], 1.0);
    apply_abs(&mut pad, ABS_X, 32767);
    apply_abs(&mut pad, ABS_RX, -32768);
    apply_abs(&mut pad, ABS_RY, 32767);
    assert_eq!(&pad.state.axes[..4], &[1.0, 1.0, -1.0, 1.0]);
    apply_abs(&mut pad, ABS_Z, 0);
    apply_abs(&mut pad, ABS_RZ, 255);
    assert_eq!(&pad.state.axes[4..6], &[-1.0, 1.0]);
}

#[test]
fn sony_and_switch_axes_use_their_own_slots() {
    let mut sony = test_pad(DeviceKind::DualShock4);
    apply_abs(&mut sony, ABS_RX, 32767);
    apply_abs(&mut sony, ABS_Z, 255);
    apply_abs(&mut sony, ABS_RZ, 255);
    apply_abs(&mut sony, ABS_RY, 32767);
    // Sony: right X in 2, triggers in 3 and 4, right Y in 5.
    assert_eq!(&sony.state.axes[2..6], &[1.0, 1.0, 1.0, 1.0]);
    assert_eq!(&sony.state.axes[..2], &[0.0, 0.0]);

    let mut switch = test_pad(DeviceKind::SwitchPro);
    apply_abs(&mut switch, ABS_RX, 32767);
    apply_abs(&mut switch, ABS_RY, -32768);
    assert_eq!(&switch.state.axes[3..5], &[1.0, -1.0]);
    // No analog triggers: Z and RZ are not bound.
    apply_abs(&mut switch, ABS_Z, 255);
    apply_abs(&mut switch, ABS_RZ, 255);
    assert_eq!(switch.state.axes[2], 0.0);
    assert_eq!(switch.state.axes[5], 0.0);
}

#[test]
fn bit_test_reads_little_endian_bytes_and_stops_at_the_end() {
    let bits = [0b0000_0101, 0b1000_0000];
    assert!(bit_test(&bits, 0));
    assert!(!bit_test(&bits, 1));
    assert!(bit_test(&bits, 2));
    assert!(!bit_test(&bits, 3));
    assert!(bit_test(&bits, 15));
    assert!(!bit_test(&bits, 16));
    assert!(!bit_test(&[], 0));
}

fn pipe() -> (OwnedFd, OwnedFd) {
    let mut fds = [0; 2];
    // SAFETY: `fds` has room for the two descriptors `pipe2` returns.
    let status = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) };
    assert_eq!(status, 0);
    // SAFETY: `pipe2` returned two open descriptors that nothing else owns.
    unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) }
}

fn send(fd: &OwnedFd, type_: u16, code: u16, value: i32) {
    let event = InputEvent {
        sec: 0,
        usec: 0,
        type_,
        code,
        value,
    };
    // SAFETY: writes the bytes of one plain `repr(C)` event.
    let written = unsafe {
        libc::write(
            fd.as_raw_fd(),
            (&event as *const InputEvent).cast(),
            size_of::<InputEvent>(),
        )
    };
    assert_eq!(written as usize, size_of::<InputEvent>());
}

#[test]
fn drain_applies_pending_events_and_goes_neutral_when_the_node_is_gone() {
    let (reader, writer) = pipe();
    let mut pad = test_pad(DeviceKind::Xbox);
    pad.fd = Some(reader);

    send(&writer, EV_KEY, BTN_SOUTH, 1);
    send(&writer, EV_ABS, ABS_X, 32767);
    send(&writer, EV_ABS, ABS_HAT0X, 1);
    send(&writer, EV_SYN, 0, 0);
    let state = drain(&mut pad);
    assert!(state.connected);
    assert_eq!(held_in(&state), [0]);
    assert_eq!(state.axes[0], 1.0);
    assert_eq!(state.hats[0], Some(9000));

    // Nothing pending: the state stands.
    assert_eq!(drain(&mut pad), state);

    // A release arrives as a key event with value 0.
    send(&writer, EV_KEY, BTN_SOUTH, 0);
    assert!(held_in(&drain(&mut pad)).is_empty());

    // The node goes away.
    drop(writer);
    let gone = drain(&mut pad);
    assert_eq!(gone, RawInputState::default());
    assert!(pad.fd.is_none());
    assert_eq!(drain(&mut pad), RawInputState::default());
}

fn held_in(state: &RawInputState) -> Vec<usize> {
    (0..128).filter(|&i| state.buttons[i]).collect()
}

#[test]
fn only_a_scan_where_nothing_opened_reports_a_permission_error() {
    let node = Path::new("/dev/input/event3");
    let error = permission_error(0, Some(node)).unwrap();
    assert!(error.0.contains("/dev/input/event3"));
    assert!(error.0.contains("`input` group"));
    // Some node opened (a uaccess seat opens the pads): no complaint.
    assert_eq!(permission_error(2, Some(node)), None);
    // Nothing refused: no controller is simply not connected.
    assert_eq!(permission_error(0, None), None);
}

#[test]
fn a_stick_within_reach_of_the_middle_rests_there_and_one_held_does_not() {
    assert_eq!(centre_of(0.0), 0.0);
    assert_eq!(centre_of(-0.15), -0.15);
    assert_eq!(centre_of(0.15), 0.15);
    // Held at open: the true middle stays, as with `LooseSticks`.
    assert_eq!(centre_of(0.25), 0.0);
    assert_eq!(centre_of(0.6), 0.0);
    assert_eq!(centre_of(-1.0), 0.0);
}

#[test]
fn recentring_zeroes_the_rest_and_keeps_both_ends_of_the_travel() {
    for centre in [-0.15, -0.1, 0.0, 0.1, 0.15] {
        assert_eq!(recentred(centre, centre), 0.0);
        assert_eq!(recentred(1.0, centre), 1.0);
        assert_eq!(recentred(-1.0, centre), -1.0);
        // Monotonic through the rest, and clamped past the ends.
        assert!(recentred(centre + 0.05, centre) > 0.0);
        assert!(recentred(centre - 0.05, centre) < 0.0);
        assert_eq!(recentred(1.5, centre), 1.0);
    }
}

#[test]
fn the_switch_pros_off_centre_sticks_rest_at_zero() {
    // Rests like the ones the pad reported when opened: left (-0.08, +0.14),
    // right (-0.14, +0.10). Each is near the game's deadzone from the middle.
    let raw = |value: f32| (value * 32767.0).round() as i32;
    let mut pad = test_pad(DeviceKind::SwitchPro);
    for (code, rest) in [
        (ABS_X, -0.08),
        (ABS_Y, 0.14),
        (ABS_RX, -0.14),
        (ABS_RY, 0.10),
    ] {
        // As `sync` does: the rest is what the raw reading normalizes to.
        let bound = pad.bindings.iter_mut().find(|b| b.code == code).unwrap();
        bound.centre = centre_of(normalize_signed(raw(rest), bound.min, bound.max));
        apply_abs(&mut pad, code, raw(rest));
    }
    assert_eq!(&pad.state.axes[..2], &[0.0, 0.0]);
    assert_eq!(&pad.state.axes[3..5], &[0.0, 0.0]);
    // The ends of the travel are still the ends.
    apply_abs(&mut pad, ABS_X, 32767);
    apply_abs(&mut pad, ABS_X, -32768);
    assert_eq!(pad.state.axes[0], -1.0);
    apply_abs(&mut pad, ABS_X, 32767);
    assert_eq!(pad.state.axes[0], 1.0);
    // A little movement reads as movement from the new rest.
    apply_abs(&mut pad, ABS_RY, raw(0.30));
    assert!(pad.state.axes[4] > 0.2 && pad.state.axes[4] < 0.3);
}

#[test]
fn pads_other_than_the_switch_pro_are_not_recentred() {
    for kind in [DeviceKind::Xbox, DeviceKind::DualSense] {
        let mut pad = test_pad(kind);
        assert!(pad.bindings.iter().all(|b| !b.recentre));
        apply_abs(&mut pad, ABS_X, 3277);
        assert!((pad.state.axes[0] - 0.1).abs() < 0.001);
    }
}

#[test]
fn ids_follow_the_pad_not_its_node_number() {
    let node = |n: u32| PathBuf::from(format!("/dev/input/event{n}"));
    // A Bluetooth pad: its own address, whatever node it gets.
    let bluetooth = |n| {
        stable_id(
            0x057e,
            0x2009,
            "ac:fa:e4:8e:b0:ee",
            "f4:28:9d:19:23:94",
            &node(n),
        )
    };
    assert_eq!(bluetooth(14), "evdev:057e:2009:ac:fa:e4:8e:b0:ee");
    assert_eq!(bluetooth(14), bluetooth(21));
    // A wired pad has no unique ID: its USB port.
    let wired = |n| stable_id(0x045e, 0x028e, "", "usb-0000:00:14.0-2/input0", &node(n));
    assert_eq!(wired(5), wired(9));
    assert_eq!(wired(5), "evdev:045e:028e:usb-0000:00:14.0-2/input0");
    // Another port, another pad: a different ID.
    let other = stable_id(0x045e, 0x028e, "", "usb-0000:00:14.0-3/input0", &node(5));
    assert_ne!(wired(5), other);
    // Nothing to go on but the node.
    assert_eq!(
        stable_id(0x1234, 0x5678, "", "", &node(7)),
        "evdev:1234:5678:/dev/input/event7"
    );
    // The model is part of the ID, so one address can't alias two models.
    assert_ne!(
        stable_id(0x057e, 0x2009, "aa", "", &node(1)),
        stable_id(0x054c, 0x09cc, "aa", "", &node(1))
    );
}

#[test]
fn identical_pads_get_numbered_in_node_order() {
    let pad = |path: &str, id: &str| {
        let mut pad = test_pad(DeviceKind::Xbox);
        pad.path = PathBuf::from(path);
        pad.info.id = id.into();
        pad
    };
    let mut pads = vec![
        pad("/dev/input/event9", "evdev:a"),
        pad("/dev/input/event4", "evdev:a"),
        pad("/dev/input/event6", "evdev:b"),
        pad("/dev/input/event12", "evdev:a"),
    ];
    number_duplicates(&mut pads);
    let by_path: Vec<_> = pads
        .iter()
        .map(|p| (p.path.display().to_string(), p.info.id.clone()))
        .collect();
    // Paths sort as text: event12 before event4 before event6 before event9.
    assert_eq!(
        by_path,
        [
            ("/dev/input/event12".into(), "evdev:a".into()),
            ("/dev/input/event4".into(), "evdev:a#2".into()),
            ("/dev/input/event6".into(), "evdev:b".into()),
            ("/dev/input/event9".into(), "evdev:a#3".into()),
        ]
    );
}

#[test]
fn a_switch_pro_stick_that_stops_short_of_the_rim_still_reads_full() {
    let mut pad = test_pad(DeviceKind::SwitchPro);
    let at = |fraction: f32| (fraction * 32767.0) as i32;
    // The measured rim: about 0.9 right, and 0.88 up (up is the minimum).
    apply_abs(&mut pad, ABS_X, at(0.90));
    assert_eq!(pad.state.axes[0], 1.0);
    apply_abs(&mut pad, ABS_Y, at(-0.88));
    assert_eq!(pad.state.axes[1], -1.0);
    // The rim seen so far is the new reach: 0.45 of 0.9 is half way.
    apply_abs(&mut pad, ABS_X, at(0.45));
    assert!((pad.state.axes[0] - 0.5).abs() < 0.01);
    // Before it has shown anything, half way to the starting reach is half.
    let mut fresh = test_pad(DeviceKind::SwitchPro);
    apply_abs(&mut fresh, ABS_X, at(0.425));
    assert!((fresh.state.axes[0] - 0.5).abs() < 0.01);
    // A stick that does go further keeps its resolution up to the new rim.
    apply_abs(&mut pad, ABS_X, at(1.0));
    assert_eq!(pad.state.axes[0], 1.0);
    apply_abs(&mut pad, ABS_X, at(0.5));
    assert!((pad.state.axes[0] - 0.5).abs() < 0.01);
}

#[test]
fn other_pads_sticks_are_not_stretched() {
    let mut pad = test_pad(DeviceKind::Xbox);
    apply_abs(&mut pad, ABS_X, (0.9 * 32767.0) as i32);
    assert!((pad.state.axes[0] - 0.9).abs() < 0.001);
}

#[test]
fn refreshing_never_waits_for_the_scan() {
    let mut manager = InputManager::new(0).unwrap();
    // The cached list answers at once; the worker's scan arrives later, and
    // a refused node is reported once, not on every refresh.
    let mut denials = 0;
    for _ in 0..50 {
        let started = Instant::now();
        match manager.refresh_devices() {
            Ok(_) => {}
            Err(error) => {
                assert!(error.0.starts_with("no permission to open"), "{error}");
                denials += 1;
            }
        }
        assert!(started.elapsed() < Duration::from_millis(250));
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(denials <= 1);
}
