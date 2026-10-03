//! Retain the first graphics failure even when a desktop driver reset hides stderr.
use egui_wgpu::wgpu;
use std::{
    collections::VecDeque,
    io::Write,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Instant,
};

const HISTORY_LIMIT: usize = 32;

#[derive(Clone)]
pub(super) struct GpuDiagnostics {
    state: Arc<Mutex<State>>,
    path: Option<PathBuf>,
}

struct State {
    adapter: String,
    started: Instant,
    history: VecDeque<String>,
    failure: Option<String>,
}

impl GpuDiagnostics {
    pub(super) fn new(adapter: &wgpu::AdapterInfo) -> Self {
        let path = if cfg!(test) {
            None
        } else {
            crate::config::config_dir().map(|directory| {
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos();
                directory
                    .join("diagnostics")
                    .join(format!("graphics-{stamp}-{}.log", std::process::id()))
            })
        };
        Self::with_path(format!("{adapter:?}"), path)
    }

    fn with_path(adapter: String, path: Option<PathBuf>) -> Self {
        Self {
            state: Arc::new(Mutex::new(State {
                adapter,
                started: Instant::now(),
                history: VecDeque::new(),
                failure: None,
            })),
            path,
        }
    }

    pub(super) fn install(&self, device: &wgpu::Device) {
        let diagnostics = self.clone();
        device.set_device_lost_callback(move |reason, message| {
            diagnostics.device_lost(reason, &message);
        });
        let diagnostics = self.clone();
        device.on_uncaptured_error(Arc::new(move |error| {
            diagnostics.fail(format!("Uncaptured GPU error: {error:?}"));
        }));
    }

    fn device_lost(&self, reason: wgpu::DeviceLostReason, message: &str) {
        // Normal device destruction also invokes the callback.
        if reason != wgpu::DeviceLostReason::Destroyed {
            self.fail(format!("Graphics device lost ({reason:?}): {message}"));
        }
    }

    pub(super) fn record(&self, message: String) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if state.failure.is_some() {
            return;
        }
        if state.history.len() == HISTORY_LIMIT {
            state.history.pop_front();
        }
        let elapsed = state.started.elapsed().as_millis();
        state.history.push_back(format!("{elapsed}ms {message}"));
    }

    pub(super) fn fail(&self, message: String) {
        let report = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.failure.is_some() {
                return;
            }
            state.failure = Some(message.clone());
            format!(
                "Lycoris graphics failure\nAdapter: {}\nRecent surface events:\n{}\nFailure: {message}\n",
                state.adapter,
                state.history.iter().cloned().collect::<Vec<_>>().join("\n")
            )
        };
        eprintln!("{report}");
        if let Some(path) = &self.path {
            let result = (|| -> std::io::Result<()> {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let mut file = std::fs::File::create_new(path)?;
                file.write_all(report.as_bytes())?;
                file.flush()
            })();
            match result {
                Ok(()) => eprintln!("Graphics diagnostics saved at {}", path.display()),
                Err(error) => eprintln!("Graphics diagnostic write failed: {error}"),
            }
        }
    }

    pub(super) fn check(&self) -> Result<(), String> {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        match &state.failure {
            Some(error) => Err(format!("{error}. Rendering stopped; restart the game.")),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/gpu_diagnostics/tests.rs"]
mod tests;
