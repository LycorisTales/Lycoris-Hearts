use clap::ValueEnum;
use std::{error::Error, fmt};

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum BackendRequest {
    Auto,
    Dx12,
    Vulkan,
}

impl BackendRequest {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Dx12 => "Dx12",
            Self::Vulkan => "Vulkan",
        }
    }

    const fn candidates(self) -> &'static [Backend] {
        match self {
            Self::Auto => &[Backend::Dx12, Backend::Vulkan],
            Self::Dx12 => &[Backend::Dx12],
            Self::Vulkan => &[Backend::Vulkan],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Backend {
    Dx12,
    Vulkan,
}

impl Backend {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Dx12 => "Dx12",
            Self::Vulkan => "Vulkan",
        }
    }

    pub(crate) const fn wgpu_backends(self) -> egui_wgpu::wgpu::Backends {
        match self {
            Self::Dx12 => egui_wgpu::wgpu::Backends::DX12,
            Self::Vulkan => egui_wgpu::wgpu::Backends::VULKAN,
        }
    }

    pub(crate) const fn wgpu_backend(self) -> egui_wgpu::wgpu::Backend {
        match self {
            Self::Dx12 => egui_wgpu::wgpu::Backend::Dx12,
            Self::Vulkan => egui_wgpu::wgpu::Backend::Vulkan,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BackendSelection {
    pub(crate) request: BackendRequest,
    pub(crate) selected: Backend,
    /// The preferred DX12 attempt's error when automatic selection reached
    /// Vulkan. Explicit requests never populate this field.
    pub(crate) fallback_error: Option<String>,
}

impl BackendSelection {
    /// Text retained in existing request/actual report fields. The actual
    /// backend and adapter remain independently queried from wgpu.
    pub(crate) fn requested_report(&self) -> String {
        match (self.request, self.fallback_error.as_deref()) {
            (BackendRequest::Auto, Some(error)) => format!(
                "Auto (DX12 preferred; DX12 initialization failed: {error}; Vulkan fallback selected)"
            ),
            (BackendRequest::Auto, None) => "Auto (DX12 preferred)".to_owned(),
            (request, None) => request.label().to_owned(),
            // Construction only attaches an error to an automatic fallback.
            (request, Some(_)) => request.label().to_owned(),
        }
    }

    pub(crate) fn summary(&self) -> String {
        match self.fallback_error.as_deref() {
            Some(error) => format!(
                "Backend selection: requested Auto; DX12 initialization failed ({error}); selected Vulkan before the first frame"
            ),
            None => format!(
                "Backend selection: requested {}; selected {} before the first frame",
                self.request.label(),
                self.selected.label()
            ),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct BackendSelectionError {
    request: BackendRequest,
    failures: Vec<(Backend, String)>,
}

impl fmt::Display for BackendSelectionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} backend request failed", self.request.label())?;
        for (backend, error) in &self.failures {
            write!(formatter, "; {}: {error}", backend.label())?;
        }
        Ok(())
    }
}

impl Error for BackendSelectionError {}

/// Try the request's startup candidates in their declared order.
///
/// The callback should finish all availability checks needed before the first
/// frame or output. Once this returns success, callers retain `selected` and do
/// not invoke this function again for runtime recovery.
pub(crate) fn select<T, E>(
    request: BackendRequest,
    mut attempt: impl FnMut(Backend) -> Result<T, E>,
) -> Result<(T, BackendSelection), BackendSelectionError>
where
    E: fmt::Display,
{
    let mut failures: Vec<(Backend, String)> = Vec::new();
    for &backend in request.candidates() {
        match attempt(backend) {
            Ok(value) => {
                let fallback_error =
                    if request == BackendRequest::Auto && backend == Backend::Vulkan {
                        failures.first().map(|(_, error)| error.clone())
                    } else {
                        None
                    };
                return Ok((
                    value,
                    BackendSelection {
                        request,
                        selected: backend,
                        fallback_error,
                    },
                ));
            }
            Err(error) => failures.push((backend, error.to_string())),
        }
    }
    Err(BackendSelectionError { request, failures })
}

#[cfg(test)]
#[path = "../tests/unit/backend_selection/tests.rs"]
mod tests;
