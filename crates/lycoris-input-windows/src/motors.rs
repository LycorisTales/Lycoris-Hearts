//! Selected motor ownership; capability/endpoint/errors never enter engine state.
#[cfg(any(windows, test))]
use crate::InputError;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MotorOutput {
    pub low_frequency: u16,
    pub high_frequency: u16,
}

impl MotorOutput {
    pub const ZERO: Self = Self {
        low_frequency: 0,
        high_frequency: 0,
    };
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MotorCapability {
    #[default]
    Unknown,
    Unsupported,
    XInputTwoMotor,
    /// HID output report 0x05 over USB.
    DualShock4Usb,
    /// HID output report 0x02 over USB, compatible-vibration mode.
    DualSenseUsb,
    /// Apple GameController haptics (CoreHaptics), one engine per handle.
    GameControllerHaptics,
}

impl MotorCapability {
    /// Whether the selected endpoint can physically reproduce the two motors.
    pub fn rumble(self) -> bool {
        matches!(
            self,
            Self::XInputTwoMotor
                | Self::DualShock4Usb
                | Self::DualSenseUsb
                | Self::GameControllerHaptics
        )
    }
}

/// The exact selected output: an XInput user slot or a HID interface path.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MotorEndpoint {
    XInput(u32),
    Hid(String),
}

#[cfg(any(windows, test))]
pub(crate) trait MotorTransport {
    fn capability(&mut self, endpoint: &MotorEndpoint) -> Result<MotorCapability, InputError>;
    fn write(&mut self, endpoint: &MotorEndpoint, output: MotorOutput) -> Result<(), InputError>;
}

#[cfg(any(windows, test))]
pub(crate) struct SelectedMotors<T: MotorTransport> {
    transport: T,
    endpoint: Option<MotorEndpoint>,
    /// An admitted endpoint that cannot rumble, kept so polls don't reopen it.
    refused: Option<MotorEndpoint>,
    capability: MotorCapability,
    submitted: Option<MotorOutput>,
    revision: u64,
}

#[cfg(any(windows, test))]
impl<T: MotorTransport> SelectedMotors<T> {
    pub(crate) fn new(transport: T) -> Self {
        Self {
            transport,
            endpoint: None,
            refused: None,
            capability: MotorCapability::Unknown,
            submitted: None,
            revision: 0,
        }
    }
    pub(crate) fn capability(&self) -> MotorCapability {
        self.capability
    }
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    fn advance(&mut self) -> Result<(), InputError> {
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or_else(|| InputError("selected motor endpoint revision exhausted".into()))?;
        Ok(())
    }

    /// Called before the selected ID or device handle is overwritten.
    pub(crate) fn release(&mut self) -> Result<(), InputError> {
        let previous = self.endpoint.take();
        self.refused = None;
        self.capability = MotorCapability::Unknown;
        self.submitted = None;
        let zero = match &previous {
            Some(endpoint) => self.transport.write(endpoint, MotorOutput::ZERO),
            None => Ok(()),
        };
        // Physical zero is attempted even if the host revision has exhausted.
        let revision = self.advance();
        zero.and(revision)
    }

    /// Exact discovered selected endpoint only. Missing selection stays missing.
    pub(crate) fn admit(&mut self, endpoint: MotorEndpoint) -> Result<(), InputError> {
        if self.endpoint.as_ref() == Some(&endpoint) || self.refused.as_ref() == Some(&endpoint) {
            return Ok(());
        }
        // A failed old zero remains best effort; invalidate before new admission.
        let _ = self.release();
        let capability = self.transport.capability(&endpoint)?;
        if !capability.rumble() {
            self.capability = MotorCapability::Unsupported;
            self.refused = Some(endpoint);
            return Ok(());
        }
        self.transport.write(&endpoint, MotorOutput::ZERO)?;
        self.advance()?;
        self.endpoint = Some(endpoint);
        self.capability = capability;
        self.submitted = Some(MotorOutput::ZERO);
        Ok(())
    }

    #[cfg(windows)]
    pub(crate) fn unsupported_selected_backend(&mut self) {
        if self.endpoint.is_none() && self.capability == MotorCapability::Unsupported {
            return;
        }
        let _ = self.release();
        self.capability = MotorCapability::Unsupported;
    }

    pub(crate) fn submit(&mut self, output: MotorOutput) -> Result<(), InputError> {
        let Some(endpoint) = self.endpoint.clone() else {
            return if output == MotorOutput::ZERO {
                Ok(())
            } else {
                Err(InputError(
                    "selected controller has no connected motor endpoint".into(),
                ))
            };
        };
        if output != MotorOutput::ZERO && !self.capability.rumble() {
            return Err(InputError(
                "selected controller motor capability is unqualified".into(),
            ));
        }
        if self.submitted == Some(output) {
            return Ok(());
        }
        match self.transport.write(&endpoint, output) {
            Ok(()) => {
                self.submitted = Some(output);
                Ok(())
            }
            Err(error) => {
                // Disconnect/send failure invalidates output, not input selection.
                let _ = self.release();
                Err(error)
            }
        }
    }
    #[cfg(windows)]
    pub(crate) fn stop(&mut self) -> Result<(), InputError> {
        self.submitted = None; // A stop is a physical fence, even after a duplicate zero.
        self.submit(MotorOutput::ZERO)
    }
}
#[cfg(any(windows, test))]
impl<T: MotorTransport> Drop for SelectedMotors<T> {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};
    #[derive(Clone)]
    struct Mock(
        Rc<RefCell<Vec<(u32, MotorOutput)>>>,
        Rc<RefCell<Option<u32>>>,
    );
    fn slot(endpoint: &MotorEndpoint) -> u32 {
        match endpoint {
            MotorEndpoint::XInput(slot) => *slot,
            MotorEndpoint::Hid(_) => 9,
        }
    }
    impl MotorTransport for Mock {
        fn capability(&mut self, endpoint: &MotorEndpoint) -> Result<MotorCapability, InputError> {
            Ok(match endpoint {
                MotorEndpoint::XInput(_) => MotorCapability::XInputTwoMotor,
                MotorEndpoint::Hid(path) if path == "usb" => MotorCapability::DualSenseUsb,
                MotorEndpoint::Hid(_) => MotorCapability::Unsupported,
            })
        }
        fn write(
            &mut self,
            endpoint: &MotorEndpoint,
            output: MotorOutput,
        ) -> Result<(), InputError> {
            let slot = slot(endpoint);
            self.0.borrow_mut().push((slot, output));
            if *self.1.borrow() == Some(slot) {
                Err(InputError("injected transport disconnect".into()))
            } else {
                Ok(())
            }
        }
    }
    #[test]
    fn old_selected_endpoint_zero_precedes_new_admission_and_drop() -> Result<(), InputError> {
        let log = Rc::new(RefCell::new(Vec::new()));
        {
            let mut motors = SelectedMotors::new(Mock(log.clone(), Rc::new(RefCell::new(None))));
            motors.admit(MotorEndpoint::XInput(0))?;
            motors.submit(MotorOutput {
                low_frequency: 51400,
                high_frequency: 65535,
            })?;
            motors.admit(MotorEndpoint::XInput(2))?;
            motors.submit(MotorOutput {
                low_frequency: 0,
                high_frequency: 65535,
            })?;
        }
        let log = log.borrow();
        assert_eq!(log[2], (0, MotorOutput::ZERO));
        assert_eq!(log[3], (2, MotorOutput::ZERO));
        assert_eq!(log.last(), Some(&(2, MotorOutput::ZERO)));
        assert!(log.iter().all(|(slot, _)| matches!(*slot, 0 | 2)));
        drop(log);
        // A Sony USB endpoint admits like XInput; a Bluetooth one never writes.
        let hid = Rc::new(RefCell::new(Vec::new()));
        let mut motors = SelectedMotors::new(Mock(hid.clone(), Rc::new(RefCell::new(None))));
        motors.admit(MotorEndpoint::Hid("bluetooth".into()))?;
        assert_eq!(motors.capability(), MotorCapability::Unsupported);
        assert!(
            motors
                .submit(MotorOutput {
                    low_frequency: 1,
                    high_frequency: 0
                })
                .is_err()
        );
        assert!(hid.borrow().is_empty());
        motors.admit(MotorEndpoint::Hid("usb".into()))?;
        assert!(motors.capability().rumble());
        motors.submit(MotorOutput {
            low_frequency: 1,
            high_frequency: 0,
        })?;
        assert_eq!(hid.borrow().len(), 2);
        Ok(())
    }
    #[test]
    fn failed_send_invalidates_then_reconnect_starts_zero_and_resubmits() -> Result<(), InputError>
    {
        let log = Rc::new(RefCell::new(Vec::new()));
        let failed = Rc::new(RefCell::new(None));
        let mut motors = SelectedMotors::new(Mock(log.clone(), failed.clone()));
        motors.admit(MotorEndpoint::XInput(1))?;
        let revision = motors.revision();
        *failed.borrow_mut() = Some(1);
        let pair = MotorOutput {
            low_frequency: 10000,
            high_frequency: 0,
        };
        assert!(motors.submit(pair).is_err());
        assert_eq!(motors.capability(), MotorCapability::Unknown);
        assert!(motors.revision() > revision);
        *failed.borrow_mut() = None;
        motors.admit(MotorEndpoint::XInput(1))?;
        motors.submit(pair)?;
        let log = log.borrow();
        assert_eq!(log[log.len() - 2], (1, MotorOutput::ZERO));
        assert_eq!(log[log.len() - 1], (1, pair));
        Ok(())
    }
}
