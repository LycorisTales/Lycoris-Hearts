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
