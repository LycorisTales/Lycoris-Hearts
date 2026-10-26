//! DualShock 4 / DualSense USB output reports for the two rumble motors.
//! Byte layouts follow Linux hid-playstation (dualshock4_output_report_common,
//! dualsense_output_report_common). Only the motor fields are made valid, so
//! the lightbar, player LEDs and triggers keep whatever the pad already shows.
use crate::{DeviceKind, MotorCapability, MotorOutput};

pub(crate) const DS4_USB_OUTPUT_LEN: usize = 32;
pub(crate) const DUALSENSE_USB_OUTPUT_LEN: usize = 48;

const DS4_USB_REPORT: u8 = 0x05;
const DS4_FLAG0_MOTOR: u8 = 0x01;

const DUALSENSE_USB_REPORT: u8 = 0x02;
/// valid_flag0 bit0 COMPATIBLE_VIBRATION, bit1 HAPTICS_SELECT: drive the
/// voice coils from the two classic motor bytes (rumble emulation).
const DUALSENSE_FLAG0_RUMBLE: u8 = 0x03;

/// Classic rumble needs the USB report length. Bluetooth pads expose longer
/// output reports whose first write switches the pad into its extended input
/// mode, which the DirectInput reader cannot parse, so they stay unsupported.
pub(crate) fn capability(kind: DeviceKind, output_report_len: usize) -> MotorCapability {
    match (kind, output_report_len) {
        (DeviceKind::DualShock4, DS4_USB_OUTPUT_LEN) => MotorCapability::DualShock4Usb,
        (DeviceKind::DualSense, DUALSENSE_USB_OUTPUT_LEN) => MotorCapability::DualSenseUsb,
        _ => MotorCapability::Unsupported,
    }
}

/// `low_frequency` is the large (left, strong) motor; `high_frequency` the
/// small (right, weak) one, matching XInput's left/right speed words.
fn motor_bytes(output: MotorOutput) -> (u8, u8) {
    (
        (output.low_frequency >> 8) as u8,
        (output.high_frequency >> 8) as u8,
    )
}

/// Report 0x02 with every flag clear. A flagged rumble report (compatible
/// vibration / haptics select) hands the actuators to rumble emulation and
/// they stay there; this one gives them back to the audio channels 3/4.
pub(crate) fn dualsense_haptics_arm_report() -> Vec<u8> {
    let mut report = vec![0; DUALSENSE_USB_OUTPUT_LEN];
    report[0] = DUALSENSE_USB_REPORT;
    report
}

pub(crate) fn report(capability: MotorCapability, output: MotorOutput) -> Option<Vec<u8>> {
    let (left, right) = motor_bytes(output);
    match capability {
        MotorCapability::DualShock4Usb => {
            let mut report = vec![0; DS4_USB_OUTPUT_LEN];
            report[0] = DS4_USB_REPORT;
            report[1] = DS4_FLAG0_MOTOR;
            report[4] = right;
            report[5] = left;
            Some(report)
        }
        MotorCapability::DualSenseUsb => {
            let mut report = vec![0; DUALSENSE_USB_OUTPUT_LEN];
            report[0] = DUALSENSE_USB_REPORT;
            report[1] = DUALSENSE_FLAG0_RUMBLE;
            report[3] = right;
            report[4] = left;
            Some(report)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usb_reports_carry_only_the_motor_fields_and_bluetooth_is_refused() {
        let output = MotorOutput {
            low_frequency: 200 * 257,
            high_frequency: u16::MAX,
        };
        let ds4 = report(capability(DeviceKind::DualShock4, 32), output).unwrap_or_default();
        assert_eq!(ds4.len(), 32);
        assert_eq!(&ds4[..6], &[0x05, 0x01, 0, 0, 255, 200]);
        assert!(
            ds4[6..].iter().all(|&b| b == 0),
            "lightbar fields stay invalid"
        );

        let ds = report(capability(DeviceKind::DualSense, 48), output).unwrap_or_default();
        assert_eq!(ds.len(), 48);
        assert_eq!(&ds[..5], &[0x02, 0x03, 0, 255, 200]);
        assert!(
            ds[5..].iter().all(|&b| b == 0),
            "LED/trigger fields stay invalid"
        );

        let arm = dualsense_haptics_arm_report();
        assert_eq!(arm.len(), 48);
        assert!(arm[0] == 0x02 && arm[1..].iter().all(|&b| b == 0));

        let zero = report(MotorCapability::DualSenseUsb, MotorOutput::ZERO).unwrap_or_default();
        assert_eq!(&zero[..5], &[0x02, 0x03, 0, 0, 0]);

        // Bluetooth output lengths (DS4 0x11 / DualSense 0x31) are refused.
        assert_eq!(
            capability(DeviceKind::DualShock4, 547),
            MotorCapability::Unsupported
        );
        assert_eq!(
            capability(DeviceKind::DualSense, 78),
            MotorCapability::Unsupported
        );
        assert_eq!(
            capability(DeviceKind::Generic, 48),
            MotorCapability::Unsupported
        );
    }
}
