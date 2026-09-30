//! A bounded discovery mailbox. OS ownership remains inside the worker factory;
//! only ordinary owned metadata crosses these channels.
use crate::InputError;
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError};

pub(crate) struct Discovery<T> {
    request: SyncSender<()>,
    result: Receiver<Result<Vec<T>, InputError>>,
    pending: bool,
}

impl<T: Send + 'static> Discovery<T> {
    pub(crate) fn spawn<P: 'static, F, G>(factory: F, mut discover: G) -> Result<Self, InputError>
    where
        F: FnOnce() -> Result<P, InputError> + Send + 'static,
        G: FnMut(&mut P) -> Result<Vec<T>, InputError> + Send + 'static,
    {
        let (request, requests) = mpsc::sync_channel(1);
        let (results, result) = mpsc::sync_channel(1);
        // P deliberately has no Send bound: the native factory constructs and
        // destroys its DirectInput interface entirely on this worker thread.
        let worker = std::thread::Builder::new()
            .name("lycoris-controller-discovery".into())
            .spawn(move || {
                let mut provider = factory();
                while requests.recv().is_ok() {
                    let answer = match &mut provider {
                        Ok(provider) => discover(provider),
                        Err(error) => Err(error.clone()),
                    };
                    if results.send(answer).is_err() {
                        break;
                    }
                }
            })
            .map_err(|error| InputError(error.to_string()))?;
        // Closing this mailbox disconnects both channels. The worker then
        // finishes any current enumeration and destroys its own provider; UI
        // shutdown never waits for an unresponsive driver call.
        drop(worker);
        let mut discovery = Self {
            request,
            result,
            pending: false,
        };
        discovery.schedule()?;
        Ok(discovery)
    }

    fn schedule(&mut self) -> Result<(), InputError> {
        if !self.pending {
            match self.request.try_send(()) {
                Ok(()) | Err(TrySendError::Full(())) => self.pending = true,
                Err(TrySendError::Disconnected(())) => {
                    return Err(InputError("Controller discovery worker stopped".into()));
                }
            }
        }
        Ok(())
    }

    /// Consume a ready answer and coalesce the next discovery request. Neither
    /// receive nor send waits for a driver or a worker to finish.
    pub(crate) fn refresh(&mut self) -> Result<Option<Vec<T>>, InputError> {
        let answer = match self.result.try_recv() {
            Ok(answer) => {
                self.pending = false;
                Some(answer)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                return Err(InputError("Controller discovery worker stopped".into()));
            }
        };
        self.schedule()?;
        answer.transpose()
    }
}

#[cfg(test)]
#[path = "../tests/unit/discovery/tests.rs"]
mod tests;
