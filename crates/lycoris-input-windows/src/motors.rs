//! Selected motor ownership; capability/endpoint/errors never enter engine state.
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
}

pub(crate) trait MotorTransport {
    fn capability(&mut self, slot: u32) -> Result<MotorCapability, InputError>;
    fn write(&mut self, slot: u32, output: MotorOutput) -> Result<(), InputError>;
}

pub(crate) struct SelectedMotors<T: MotorTransport> {
    transport: T,
    endpoint: Option<u32>,
    capability: MotorCapability,
    submitted: Option<MotorOutput>,
    revision: u64,
}

impl<T: MotorTransport> SelectedMotors<T> {
    pub(crate) fn new(transport: T) -> Self {
        Self {
            transport,
            endpoint: None,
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
        self.capability = MotorCapability::Unknown;
        self.submitted = None;
        let zero = match previous {
            Some(slot) => self.transport.write(slot, MotorOutput::ZERO),
            None => Ok(()),
        };
        // Physical zero is attempted even if the host revision has exhausted.
        let revision = self.advance();
        zero.and(revision)
    }

    /// Exact discovered selected XInput slot only. Missing selection stays missing.
    pub(crate) fn admit(&mut self, slot: u32) -> Result<(), InputError> {
        if self.endpoint == Some(slot) {
            return Ok(());
        }
        // A failed old zero remains best effort; invalidate before new admission.
        let _ = self.release();
        let capability = self.transport.capability(slot)?;
        self.transport.write(slot, MotorOutput::ZERO)?;
        self.advance()?;
        self.endpoint = Some(slot);
        self.capability = capability;
        self.submitted = Some(MotorOutput::ZERO);
        Ok(())
    }

    pub(crate) fn unsupported_selected_backend(&mut self) {
        if self.endpoint.is_none() && self.capability == MotorCapability::Unsupported {
            return;
        }
        let _ = self.release();
        self.capability = MotorCapability::Unsupported;
    }

    pub(crate) fn submit(&mut self, output: MotorOutput) -> Result<(), InputError> {
        let Some(slot) = self.endpoint else {
            return if output == MotorOutput::ZERO {
                Ok(())
            } else {
                Err(InputError(
                    "selected controller has no connected motor endpoint".into(),
                ))
            };
        };
        if output != MotorOutput::ZERO && self.capability != MotorCapability::XInputTwoMotor {
            return Err(InputError(
                "selected controller motor capability is unqualified".into(),
            ));
        }
        if self.submitted == Some(output) {
            return Ok(());
        }
        match self.transport.write(slot, output) {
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
    pub(crate) fn stop(&mut self) -> Result<(), InputError> {
        self.submitted = None; // A stop is a physical fence, even after a duplicate zero.
        self.submit(MotorOutput::ZERO)
    }
}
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
    impl MotorTransport for Mock {
        fn capability(&mut self, _: u32) -> Result<MotorCapability, InputError> {
            Ok(MotorCapability::XInputTwoMotor)
        }
        fn write(&mut self, slot: u32, output: MotorOutput) -> Result<(), InputError> {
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
            motors.admit(0)?;
            motors.submit(MotorOutput {
                low_frequency: 51400,
                high_frequency: 65535,
            })?;
            motors.admit(2)?;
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
        Ok(())
    }
    #[test]
    fn failed_send_invalidates_then_reconnect_starts_zero_and_resubmits() -> Result<(), InputError>
    {
        let log = Rc::new(RefCell::new(Vec::new()));
        let failed = Rc::new(RefCell::new(None));
        let mut motors = SelectedMotors::new(Mock(log.clone(), failed.clone()));
        motors.admit(1)?;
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
        motors.admit(1)?;
        motors.submit(pair)?;
        let log = log.borrow();
        assert_eq!(log[log.len() - 2], (1, MotorOutput::ZERO));
        assert_eq!(log[log.len() - 1], (1, pair));
        Ok(())
    }
}
