use super::*;
#[test]
fn xinput_duplicate_filter_prefers_exact_interface_and_bounds_fallback() {
    let xbox = (0x045e, 0x028e);
    let products = [xbox];
    assert!(is_xinput_duplicate(
        Some(r"\\?\HID#VID_045E&PID_028E&IG_00"),
        xbox.0,
        xbox.1,
        &[]
    ));
    assert!(is_xinput_duplicate(
        Some(r"\\?\hid#vid_045e&pid_028e&ig_01"),
        xbox.0,
        xbox.1,
        &[]
    ));
    assert!(is_xinput_duplicate(None, xbox.0, xbox.1, &products));
    assert!(!is_xinput_duplicate(None, 0x054c, 0x09cc, &products));
    assert!(!is_xinput_duplicate(None, 0x1234, 0x5678, &products));
    // A real non-shadow path wins even when another pad shares VID/PID.
    assert!(!is_xinput_duplicate(
        Some(r"\\?\HID#VID_045E&PID_028E&MI_00"),
        xbox.0,
        xbox.1,
        &products
    ));
}
#[test]
fn explicitly_selected_absent_device_clears_previous_handle() {
    let mut selected = Some("old-controller".to_owned());
    let mut active = Some(42);
    assert_eq!(
        replace_selection(
            &mut selected,
            &mut active,
            Some("absent-controller".to_owned())
        ),
        Some(42)
    );
    assert!(active.is_none());
    assert_eq!(selected.as_deref(), Some("absent-controller"));
    assert_eq!(replace_selection(&mut selected, &mut active, None), None);
    assert!(selected.is_none());
}
#[test]
fn sony_requires_complete_capabilities() {
    assert_eq!(
        classify_device(0x054c, 0x09cc, 6, 14, 1),
        DeviceKind::DualShock4
    );
    assert_eq!(
        classify_device(0x054c, 0x0ce6, 6, 15, 1),
        DeviceKind::DualSense
    );
    assert_eq!(
        classify_device(0x054c, 0x09cc, 2, 14, 1),
        DeviceKind::Generic
    );
    assert_eq!(
        classify_device(0x1234, 0x09cc, 6, 14, 1),
        DeviceKind::Generic
    );
}
#[test]
fn endpoints_and_neutral() {
    assert_eq!(normalize_thumb(i16::MIN), -1.0);
    assert_eq!(normalize_thumb(i16::MAX), 1.0);
    assert_eq!(normalize_thumb(0), 0.0);
    assert_eq!(normalize_signed(0, 0, 65535), -1.0);
    assert_eq!(normalize_signed(65535, 0, 65535), 1.0);
    assert_eq!(normalize_signed(0, 4, 4), 0.0);
    assert_eq!(normalize_hat(u32::MAX), None);
    assert_eq!(normalize_hat(31500), Some(31500));
    assert!(!RawInputState::default().connected);
}

#[test]
fn reported_sony_layout_requires_actual_indices_and_preserves_models() {
    let axes = [0, 1, 2, 3, 4, 5];
    let buttons: Vec<_> = (0..14).collect();
    for (pid, kind) in [
        (0x05c4, DeviceKind::DualShock4),
        (0x09cc, DeviceKind::DualShock4),
        (0x0ce6, DeviceKind::DualSense),
        (0x0df2, DeviceKind::DualSense),
    ] {
        assert_eq!(
            classify_reported_device(0x054c, pid, &axes, &buttons, &[0]),
            kind
        );
        assert_eq!(
            classify_reported_device(0x054c, pid, &[0, 1, 2, 4, 5, 7], &buttons, &[0]),
            DeviceKind::Generic
        );
        assert_eq!(
            classify_reported_device(0x054c, pid, &axes, &buttons, &[2]),
            DeviceKind::Generic
        );
    }
}
#[test]
fn switch_pro_needs_its_one_right_stick_pair() {
    let buttons: Vec<_> = (0..16).collect();
    for axes in [[0, 1, 3, 4], [0, 1, 2, 5]] {
        assert_eq!(
            classify_reported_device(0x057e, 0x2009, &axes, &buttons, &[0]),
            DeviceKind::SwitchPro
        );
        assert_eq!(
            classify_reported_device(0x1234, 0x2009, &axes, &buttons, &[0]),
            DeviceKind::Generic
        );
    }
    for axes in [&[0, 1, 2, 3, 4, 5][..], &[0, 1, 3, 5], &[0, 1, 3]] {
        assert_eq!(
            classify_reported_device(0x057e, 0x2009, axes, &buttons, &[0]),
            DeviceKind::Generic
        );
    }
    assert_eq!(DeviceKind::SwitchPro.button_name(0), Some("B"));
    assert_eq!(DeviceKind::SwitchPro.stick_axis(4), Some((true, true)));
    assert_eq!(DeviceKind::SwitchPro.trigger_name(6), None);
}
#[test]
fn stick_reach_stretches_each_half_to_the_furthest_value_seen() {
    let mut reach = StickReach::default();
    assert_eq!(reach.stretch(0, 0.25), 0.5);
    assert_eq!(reach.stretch(0, 0.8), 1.0);
    assert_eq!(reach.stretch(0, 0.4), 0.5);
    assert_eq!(reach.stretch(0, -0.25), -0.5);
    assert_eq!(reach.stretch(1, 0.25), 0.5);
    assert_eq!(reach.stretch(0, f32::NAN), 0.0);
}
#[test]
fn switch2_pro_report_reads_buttons_sticks_and_dpad() {
    // A resting report from the pad: no buttons, sticks near centre.
    let mut report = [0u8; 64];
    report[..17].copy_from_slice(&[
        0x05, 0x8b, 0xc5, 0x04, 0, 0, 0, 0, 0, 0, 0, 0x23, 0xc8, 0x89, 0xa7, 0x68, 0x7e,
    ]);
    let mut sticks = LooseSticks::starting_at(0.7);
    let rest = read_switch2_pro(&report, &mut sticks).unwrap();
    assert!(rest.connected);
    assert!(rest.buttons.iter().all(|b| !b));
    assert_eq!(rest.hats[0], None);
    // The first report's rest is each stick's centre.
    assert_eq!(rest.axes, [0.0; 8]);
    // B, ZL, Home and GL; D-pad up and left.
    report[5] = 0x04;
    report[6] = 0x10;
    report[7] = 0x80 | 0x02 | 0x08;
    report[8] = 0x02;
    // Left stick full up (raw 4095), right stick full left (raw 0).
    report[12] = (report[12] & 0x0f) | 0xf0;
    report[13] = 0xff;
    report[14] = 0;
    report[15] &= 0xf0;
    let pressed = read_switch2_pro(&report, &mut sticks).unwrap();
    let down: Vec<_> = (0..17).filter(|i| pressed.buttons[*i]).collect();
    assert_eq!(down, [0, 6, 12, 16]);
    assert_eq!(pressed.hats[0], Some(31500));
    assert_eq!(pressed.axes[1], -1.0);
    assert_eq!(pressed.axes[3], -1.0);
    assert_eq!(DeviceKind::Switch2Pro.button_name(16), Some("GL"));
    assert_eq!(DeviceKind::Switch2Pro.stick_axis(3), Some((true, false)));
    assert!(read_switch2_pro(&report[..16], &mut sticks).is_none());
    report[0] = 0x09;
    assert!(read_switch2_pro(&report, &mut sticks).is_none());
}
#[test]
fn loose_sticks_centre_on_the_first_rest_unless_held() {
    let mut sticks = LooseSticks::starting_at(0.5);
    assert_eq!(sticks.read(&[(0, 0.125), (1, 0.625)])[..2], [0.0, 1.0]);
    // Measured from the 0.125 centre; the held axis keeps the true middle.
    assert_eq!(sticks.read(&[(0, 0.375), (1, 0.0)])[..2], [0.5, 0.0]);
}
#[test]
fn switch_pro_report_reads_buttons_sticks_and_dpad() {
    // A resting full report: no buttons, sticks a little off the middle.
    let mut report = [0u8; 64];
    report[..12].copy_from_slice(&[
        0x30, 0x8b, 0x90, 0, 0, 0, 0x23, 0x78, 0x85, 0xa5, 0x08, 0x7e,
    ]);
    let mut sticks = LooseSticks::starting_at(0.7);
    let rest = read_switch1_pro(&report, &mut sticks).unwrap();
    assert!(rest.connected);
    assert!(rest.buttons.iter().all(|b| !b));
    assert_eq!(rest.hats[0], None);
    // The first report's rest is each stick's centre.
    assert_eq!(rest.axes, [0.0; 8]);
    // B, ZL, ZR and Home; D-pad up and left.
    report[3] = 0x04 | 0x80;
    report[4] = 0x10;
    report[5] = 0x80 | 0x02 | 0x08;
    // Left stick full up (raw 4095), right stick full left (raw 0).
    report[7] = (report[7] & 0x0f) | 0xf0;
    report[8] = 0xff;
    report[9] = 0;
    report[10] &= 0xf0;
    let pressed = read_switch1_pro(&report, &mut sticks).unwrap();
    let down: Vec<_> = (0..14).filter(|i| pressed.buttons[*i]).collect();
    assert_eq!(down, [0, 6, 7, 12]);
    assert_eq!(pressed.hats[0], Some(31500));
    assert_eq!(pressed.axes[1], -1.0);
    assert_eq!(pressed.axes[3], -1.0);
    assert_eq!(DeviceKind::SwitchPro.button_name(13), Some("Capture"));
    // A subcommand reply carries the same bytes; the start-up echo and short
    // reports are not input.
    report[0] = 0x21;
    assert!(read_switch1_pro(&report, &mut sticks).is_some());
    report[0] = 0x81;
    assert!(read_switch1_pro(&report, &mut sticks).is_none());
    report[0] = 0x30;
    assert!(read_switch1_pro(&report[..11], &mut sticks).is_none());
}
#[test]
fn switch_pro_face_shoulder_and_stick_buttons_land_on_their_slots() {
    let mut sticks = LooseSticks::starting_at(0.7);
    let mut slot = |bytes: [u8; 3]| {
        let mut report = [0u8; 12];
        report[0] = 0x30;
        report[3..6].copy_from_slice(&bytes);
        let state = read_switch1_pro(&report, &mut sticks).unwrap();
        (0..14).filter(|i| state.buttons[*i]).collect::<Vec<_>>()
    };
    // Right byte: Y X B A (SR SL ignored) R ZR.
    assert_eq!(slot([0x01, 0, 0]), [2]);
    assert_eq!(slot([0x02, 0, 0]), [3]);
    assert_eq!(slot([0x08, 0, 0]), [1]);
    assert_eq!(slot([0x40, 0, 0]), [5]);
    // Shared byte: Minus Plus R-stick L-stick Home Capture.
    assert_eq!(slot([0, 0x01, 0]), [8]);
    assert_eq!(slot([0, 0x02, 0]), [9]);
    assert_eq!(slot([0, 0x08, 0]), [10]);
    assert_eq!(slot([0, 0x04, 0]), [11]);
    assert_eq!(slot([0, 0x20, 0]), [13]);
    // Left byte: L, and the D-pad is a hat, not buttons.
    assert_eq!(slot([0, 0, 0x40]), [4]);
    assert_eq!(slot([0, 0, 0x0f]), Vec::<usize>::new());
}
