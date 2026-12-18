//! Optional desktop composition timing for the viewer. Keep DWM calls off
//! the presentation thread and publish only the latest complete sample.

#[cfg(windows)]
pub use native::DwmCompositionProbe;

#[cfg(not(windows))]
pub enum DwmCompositionProbe {}

#[cfg(not(windows))]
impl DwmCompositionProbe {
    pub fn start() -> Result<Self, String> {
        Err("The DWM composition probe requires Windows".to_owned())
    }

    pub fn sample(&self) -> Result<(u64, u64), String> {
        match *self {}
    }
}

#[cfg(windows)]
mod native {
    use std::{
        sync::{Arc, Mutex, mpsc},
        thread::{self, JoinHandle},
        time::Duration,
    };
    use windows::Win32::{
        Foundation::HWND,
        Graphics::Dwm::{DWM_TIMING_INFO, DwmGetCompositionTimingInfo},
    };

    type Sample = Result<(u64, u64), String>;

    #[allow(unsafe_code)]
    fn timing() -> Sample {
        let mut info = DWM_TIMING_INFO {
            cbSize: size_of::<DWM_TIMING_INFO>() as u32,
            ..Default::default()
        };
        // SAFETY: a null HWND requests desktop timing. The SDK structure
        // has its required size and remains writable throughout the call.
        unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut info) }
            .map_err(|error| format!("DwmGetCompositionTimingInfo failed: {error}"))?;
        Ok((info.cRefresh, info.qpcVBlank))
    }

    pub struct DwmCompositionProbe {
        latest: Arc<Mutex<Sample>>,
        stop: mpsc::Sender<()>,
        worker: Option<JoinHandle<()>>,
    }

    impl DwmCompositionProbe {
        pub fn start() -> Result<Self, String> {
            Self::start_with(timing)
        }

        fn start_with(mut read: impl FnMut() -> Sample + Send + 'static) -> Result<Self, String> {
            let (ready, first) = mpsc::sync_channel(1);
            let (stop, stopped) = mpsc::channel();
            let worker = thread::Builder::new()
                .name("lycoris-dwm-probe".into())
                .spawn(move || {
                    let initial = match read() {
                        Ok(sample) => sample,
                        Err(error) => {
                            let _ = ready.send(Err(error));
                            return;
                        }
                    };
                    let mut vblank = initial.1;
                    let latest = Arc::new(Mutex::new(Ok(initial)));
                    if ready.send(Ok(Arc::clone(&latest))).is_err() {
                        return;
                    }
                    while let Err(mpsc::RecvTimeoutError::Timeout) =
                        stopped.recv_timeout(Duration::from_micros(500))
                    {
                        let next = read();
                        // cRefresh may change on successive queries for a
                        // single vblank. Keep the first counter for each one.
                        if let Ok((_, timestamp)) = next {
                            if timestamp == vblank {
                                continue;
                            }
                            vblank = timestamp;
                        }
                        let failed = next.is_err();
                        *latest.lock().unwrap_or_else(|e| e.into_inner()) = next;
                        if failed {
                            break;
                        }
                    }
                })
                .map_err(|error| format!("Could not start DWM composition probe: {error}"))?;
            let latest = first
                .recv_timeout(Duration::from_secs(1))
                .map_err(|error| format!("No initial DWM composition sample: {error}"))??;
            Ok(Self {
                latest,
                stop,
                worker: Some(worker),
            })
        }

        /// Desktop refresh counter and QPC timestamp at the last vblank.
        pub fn sample(&self) -> Sample {
            let sample = self
                .latest
                .lock()
                .map_err(|_| "DWM composition sample lock poisoned".to_owned())?
                .clone()?;
            if self.worker.as_ref().is_some_and(JoinHandle::is_finished) {
                return Err("DWM composition probe stopped".into());
            }
            Ok(sample)
        }
    }

    impl Drop for DwmCompositionProbe {
        fn drop(&mut self) {
            let _ = self.stop.send(());
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn only_new_vblanks_replace_the_sample_and_errors_stop_sampling() -> Result<(), String> {
            let (send, input) = mpsc::channel::<Sample>();
            let (request, polls) = mpsc::channel();
            let timeout = Duration::from_secs(2);
            send.send(Ok((10, 100))).map_err(|e| e.to_string())?;
            let probe = DwmCompositionProbe::start_with(move || {
                let _ = request.send(());
                input.recv_timeout(timeout).map_err(|e| e.to_string())?
            })?;
            // Each subsequent poll starts after the preceding sample was handled.
            polls.recv_timeout(timeout).map_err(|e| e.to_string())?;
            polls.recv_timeout(timeout).map_err(|e| e.to_string())?;
            for (counter, timestamp, expected) in [(11, 100, (10, 100)), (12, 200, (12, 200))] {
                send.send(Ok((counter, timestamp)))
                    .map_err(|e| e.to_string())?;
                polls.recv_timeout(timeout).map_err(|e| e.to_string())?;
                assert_eq!(probe.sample()?, expected);
            }
            send.send(Err("DWM failed".into()))
                .map_err(|e| e.to_string())?;
            assert_eq!(
                polls.recv_timeout(timeout),
                Err(mpsc::RecvTimeoutError::Disconnected)
            );
            assert_eq!(probe.sample(), Err("DWM failed".to_owned()));
            Ok(())
        }

        #[test]
        fn startup_reports_query_failure() {
            assert!(matches!(
                DwmCompositionProbe::start_with(|| Err("no compositor".into())),
                Err(error) if error == "no compositor"
            ));
        }

        #[test]
        #[ignore = "requires an active Windows desktop"]
        fn desktop_reports_advancing_vblank_timestamps() -> Result<(), String> {
            let probe = DwmCompositionProbe::start()?;
            let (_, first) = probe.sample()?;
            let start = std::time::Instant::now();
            while start.elapsed() < Duration::from_secs(2) {
                thread::sleep(Duration::from_millis(5));
                if probe.sample()?.1 > first {
                    return Ok(());
                }
            }
            Err("DWM vblank timestamp did not advance".into())
        }
    }
}
