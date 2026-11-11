use clap::ValueEnum;
use std::{error::Error, fmt};

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum BackendRequest {
    Auto,
    Dx12,
    Vulkan,
    Metal,
}

impl BackendRequest {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Dx12 => "Dx12",
            Self::Vulkan => "Vulkan",
            Self::Metal => "Metal",
        }
    }

    const fn candidates(self) -> &'static [Backend] {
        match self {
            Self::Auto => AUTO,
            Self::Dx12 => &[Backend::Dx12],
            Self::Vulkan => &[Backend::Vulkan],
            Self::Metal => &[Backend::Metal],
        }
    }
}

/// Auto's startup order on this platform. An explicit request for a backend
/// the platform lacks fails like any other unavailable backend.
///
/// Windows tries Vulkan first (2026-11-03): wgpu's DX12 command translation
/// cost the GTX 970 machine's Archdemon battle 6.4 ms a picture at
/// `finish` against Vulkan's 1.9 ms. It also takes the NVIDIA DX12 MSAA
/// policy's one-triangle additive draws. That battle ran 15.6 ms frames
/// (p50) on DX12 and 7.9 ms on Vulkan. DX12 stays the fallback when no
/// Vulkan device starts.
#[cfg(windows)]
const AUTO: &[Backend] = &[Backend::Vulkan, Backend::Dx12];
#[cfg(target_vendor = "apple")]
const AUTO: &[Backend] = &[Backend::Metal];
#[cfg(not(any(windows, target_vendor = "apple")))]
const AUTO: &[Backend] = &[Backend::Vulkan];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Dx12,
    Vulkan,
    Metal,
}

impl Backend {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Dx12 => "Dx12",
            Self::Vulkan => "Vulkan",
            Self::Metal => "Metal",
        }
    }

    /// The name in report prose.
    const fn name(self) -> &'static str {
        match self {
            Self::Dx12 => "DX12",
            Self::Vulkan => "Vulkan",
            Self::Metal => "Metal",
        }
    }

    pub const fn wgpu_backends(self) -> egui_wgpu::wgpu::Backends {
        match self {
            Self::Dx12 => egui_wgpu::wgpu::Backends::DX12,
            Self::Vulkan => egui_wgpu::wgpu::Backends::VULKAN,
            Self::Metal => egui_wgpu::wgpu::Backends::METAL,
        }
    }

    pub const fn wgpu_backend(self) -> egui_wgpu::wgpu::Backend {
        match self {
            Self::Dx12 => egui_wgpu::wgpu::Backend::Dx12,
            Self::Vulkan => egui_wgpu::wgpu::Backend::Vulkan,
            Self::Metal => egui_wgpu::wgpu::Backend::Metal,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackendSelection {
    pub(crate) request: BackendRequest,
    pub selected: Backend,
    /// The preferred backend's error when automatic selection reached a later
    /// candidate (Vulkan → DX12 on Windows). Explicit requests never populate
    /// this field.
    pub(crate) fallback_error: Option<String>,
}

impl BackendSelection {
    /// Text retained in existing request/actual report fields. The actual
    /// backend and adapter remain independently queried from wgpu.
    pub fn requested_report(&self) -> String {
        let preferred = AUTO[0].name();
        match (self.request, self.fallback_error.as_deref()) {
            (BackendRequest::Auto, Some(error)) => format!(
                "Auto ({preferred} preferred; {preferred} initialization failed: {error}; {} fallback selected)",
                self.selected.name()
            ),
            (BackendRequest::Auto, None) => format!("Auto ({preferred} preferred)"),
            (request, None) => request.label().to_owned(),
            // Construction only attaches an error to an automatic fallback.
            (request, Some(_)) => request.label().to_owned(),
        }
    }

    pub fn summary(&self) -> String {
        match self.fallback_error.as_deref() {
            Some(error) => format!(
                "Backend selection: requested Auto; {} initialization failed ({error}); selected {} before the first frame",
                AUTO[0].name(),
                self.selected.name()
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
pub struct BackendSelectionError {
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
pub fn select<T, E>(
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
                let fallback_error = if request == BackendRequest::Auto {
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

/// Ask the device for no more than the adapter offers. egui-wgpu requests
/// wgpu's default limits, and the iOS Simulator's Metal adapter is below one
/// of them (`max_inter_stage_shader_variables`: 15 against 16), so creating
/// the device failed there and the app stayed black. The game's shaders pass
/// at most eight locations between stages. Register it after every other
/// descriptor change, so it trims the final request.
pub(crate) fn fit_limits_to_adapter(setup: &mut egui_wgpu::WgpuSetupCreateNew) {
    let previous = std::sync::Arc::clone(&setup.device_descriptor);
    setup.device_descriptor = std::sync::Arc::new(move |adapter| {
        let mut descriptor = previous(adapter);
        descriptor.required_limits = descriptor
            .required_limits
            .clone()
            .or_worse_values_from(&adapter.limits());
        descriptor
    });
}

#[cfg(test)]
#[path = "../tests/unit/backend_selection/tests.rs"]
mod tests;
