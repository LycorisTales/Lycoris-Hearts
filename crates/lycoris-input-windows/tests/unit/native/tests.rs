use super::*;
#[test]
fn sparse_controls_preserve_raw_slots() {
    let mut controls = Controls::default();
    for guid in [GUID_XAxis, GUID_YAxis, GUID_RzAxis] {
        controls.record(&DIDEVICEOBJECTINSTANCEW {
            guidType: guid,
            dwType: DIDFT_ABSAXIS,
            ..Default::default()
        });
    }
    controls.record(&DIDEVICEOBJECTINSTANCEW {
        guidType: GUID_Button,
        dwType: DIDFT_PSHBUTTON | (7 << 8),
        ..Default::default()
    });
    controls.record(&DIDEVICEOBJECTINSTANCEW {
        guidType: GUID_POV,
        dwType: DIDFT_POV | (2 << 8),
        ..Default::default()
    });
    controls.sort();
    assert_eq!(controls.axes, vec![0, 1, 5]);
    assert_eq!(controls.buttons, vec![7]);
    assert_eq!(controls.hats, vec![2]);
}

#[test]
fn xinput_masks_and_axes_decode_into_the_slots_used_by_binding_labels() {
    use windows::Win32::UI::Input::XboxController::XINPUT_GAMEPAD_BUTTON_FLAGS;
    for (mask, index, label) in [
        (0x1000, 0, "A"),
        (0x2000, 1, "B"),
        (0x4000, 2, "X"),
        (0x8000, 3, "Y"),
        (0x0100, 4, "LB"),
        (0x0200, 5, "RB"),
        (0x0020, 6, "View / Back"),
        (0x0010, 7, "Menu / Start"),
        (0x0040, 8, "Left Stick Click"),
        (0x0080, 9, "Right Stick Click"),
    ] {
        let pad = XINPUT_GAMEPAD {
            wButtons: XINPUT_GAMEPAD_BUTTON_FLAGS(mask),
            ..Default::default()
        };
        let decoded = decode_xinput_pad(&pad);
        assert!(decoded.buttons[index]);
        assert_eq!(decoded.buttons.iter().filter(|v| **v).count(), 1);
        assert_eq!(DeviceKind::Xbox.button_name(index), Some(label));
    }
    let decoded = decode_xinput_pad(&XINPUT_GAMEPAD {
        wButtons: XINPUT_GAMEPAD_BUTTON_FLAGS(1 | 8),
        sThumbLX: i16::MAX,
        sThumbLY: i16::MIN,
        sThumbRX: i16::MIN,
        sThumbRY: i16::MAX,
        bLeftTrigger: 0,
        bRightTrigger: 255,
    });
    assert_eq!(&decoded.axes[..6], &[1.0, 1.0, -1.0, -1.0, -1.0, 1.0]);
    assert_eq!(decoded.hats[0], Some(4500));
}
