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
fn native_slot_labels_distinguish_cross_from_x_and_share_from_create() {
    assert_eq!(DeviceKind::Xbox.button_name(2), Some("X"));
    assert_eq!(DeviceKind::DualShock4.button_name(1), Some("Cross"));
    assert_eq!(DeviceKind::DualShock4.button_name(8), Some("Share"));
    assert_eq!(DeviceKind::DualSense.button_name(8), Some("Create"));
    assert_eq!(DeviceKind::Xbox.trigger_name(4), Some("LT"));
    assert_eq!(DeviceKind::DualSense.trigger_name(3), Some("L2"));
    assert_eq!(DeviceKind::DualSense.stick_axis(5), Some((true, true)));
    assert_eq!(DeviceKind::DualSense.stick_axis(3), None);
    assert_eq!(DeviceKind::Generic.button_name(1), None);
    assert_eq!(DeviceKind::Xbox.button_name(12), None);
}
