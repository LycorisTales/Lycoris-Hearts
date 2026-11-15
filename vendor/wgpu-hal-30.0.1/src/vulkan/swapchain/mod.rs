use alloc::boxed::Box;
use core::{any::Any, fmt::Debug, time::Duration};

use crate::vulkan::{semaphore_list::SemaphoreType, DeviceShared};

pub(super) use native::*;

mod native;
mod pacing;

/// How many refreshes each FIFO picture stays on screen before the next one
/// replaces it, as set by [`super::Surface::set_present_hold`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PresentHold {
    /// Refreshes per picture, 2 or more.
    pub refreshes: u32,
    /// One refresh of the display.
    pub period: Duration,
}

impl PresentHold {
    const PERIOD_BITS: u32 = 27;
    const PERIOD_MASK: u32 = (1 << Self::PERIOD_BITS) - 1;

    /// Packs a hold into one atomic word; 0 is no hold. A period too long to
    /// pack (over about 134 ms) is no hold too.
    pub fn pack(refreshes: u32, period: Duration) -> u32 {
        let nanos = u32::try_from(period.as_nanos()).unwrap_or(u32::MAX);
        if refreshes <= 1 || nanos == 0 || nanos > Self::PERIOD_MASK {
            return 0;
        }
        (refreshes.min(u32::MAX >> Self::PERIOD_BITS) << Self::PERIOD_BITS) | nanos
    }

    pub fn unpack(packed: u32) -> Option<Self> {
        let refreshes = packed >> Self::PERIOD_BITS;
        let nanos = packed & Self::PERIOD_MASK;
        (refreshes > 1 && nanos > 0).then(|| Self {
            refreshes,
            period: Duration::from_nanos(u64::from(nanos)),
        })
    }
}

/// Win32 `HWND`, handed to a Win32 [`NativeSurface`] at construction so it can
/// build its [`DxgiHdrSource`](crate::auxil::dxgi::hdr::DxgiHdrSource) for the
/// display-HDR query. Borrowed from the app's window.
///
/// A newtype rather than a bare `isize` so the cfg lives in one place: off Windows
/// it is an uninhabited enum, so the non-Windows surface paths can't construct one
/// and the constructor signatures stay cfg-free.
#[cfg(windows)]
#[derive(Clone, Copy)]
pub(crate) struct WindowHandle(pub(crate) windows::Win32::Foundation::HWND);

#[cfg(not(windows))]
#[derive(Clone, Copy)]
pub(crate) enum WindowHandle {}

pub(super) trait Surface: Send + Sync + 'static {
    /// Returns the surface capabilities for the given adapter.
    ///
    /// Returns `None` if the surface is not compatible with the adapter.
    fn surface_capabilities(&self, adapter: &super::Adapter) -> Option<crate::SurfaceCapabilities>;

    /// Creates a swapchain for the surface with the given configuration.
    ///
    /// If this is not the first swapchain created for the surface, the old swapchain
    /// must be provided. [`Swapchain::release_resources`] must be called on the old swapchain
    /// before calling this method.
    unsafe fn create_swapchain(
        &self,
        device: &super::Device,
        config: &crate::SurfaceConfiguration,
        provided_old_swapchain: Option<Box<dyn Swapchain>>,
    ) -> Result<Box<dyn Swapchain>, crate::SurfaceError>;

    /// This surface's current display HDR info, if it can report it.
    ///
    /// `Some` only for Win32 surfaces (read through DXGI); `None` otherwise
    /// (Wayland / X11 / Android / Metal), which is the default.
    fn display_hdr_info(&self) -> Option<wgt::DisplayHdrInfo> {
        None
    }

    /// Allows downcasting to the concrete type.
    fn as_any(&self) -> &dyn Any;
}

pub(super) trait Swapchain: Send + Sync + 'static {
    /// Releases all resources associated with the swapchain, without
    /// destroying the swapchain itself. Must be called before calling
    /// either [`Surface::create_swapchain`] or dropping the swapchain.
    ///
    /// The swapchain must not be in use when this is called.
    unsafe fn release_resources(&mut self, device: &super::Device);

    /// Acquires the next available surface texture for rendering.
    ///
    /// `timeout` specifies the maximum time to wait for an image to become available.
    /// If `None` is specified, this function will wait indefinitely.
    ///
    /// Returns `Err(SurfaceError::Timeout)` if the timeout elapsed before an image became available.
    unsafe fn acquire(
        &mut self,
        timeout: Option<Duration>,
        fence: &super::Fence,
    ) -> Result<crate::AcquiredSurfaceTexture<crate::api::Vulkan>, crate::SurfaceError>;

    /// Tries to discard the acquired texture without presenting it.
    ///
    /// In practice, this doesn't really work in the current implementations.
    unsafe fn discard_texture(
        &mut self,
        texture: super::SurfaceTexture,
    ) -> Result<(), crate::SurfaceError>;

    /// Presents the given surface texture using the queue, holding the
    /// picture before it on screen for `hold` when one is set.
    unsafe fn present(
        &mut self,
        queue: &super::Queue,
        texture: crate::vulkan::SurfaceTexture,
        hold: Option<PresentHold>,
    ) -> Result<(), crate::SurfaceError>;

    /// Allows downcasting to the concrete type.
    fn as_any(&self) -> &dyn Any;

    /// Allows downcasting to the concrete type mutably.
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

/// Swapchain specific metadata associated with a surface texture.
pub(super) trait SurfaceTextureMetadata: Debug + Send + Sync + 'static {
    /// Returns a guard which can yield the semaphores needed for submission using this swapchain texture.
    fn get_semaphore_guard(&self) -> Box<dyn SwapchainSubmissionSemaphoreGuard + '_>;

    /// Allows downcasting to the concrete type.
    fn as_any(&self) -> &dyn Any;
}

/// Guard type for managing swapchain submission semaphores.
pub(super) trait SwapchainSubmissionSemaphoreGuard {
    /// Sets the Fence value for this submission.
    fn set_used_fence_value(&mut self, value: u64);

    /// Gets semaphores to wait on before doing GPU work for this swapchain texture.
    fn get_acquire_wait_semaphore(&mut self) -> Option<SemaphoreType>;

    /// Gets the semaphore to signal when GPU work for this swapchain texture is complete.
    fn get_submit_signal_semaphore(
        &mut self,
        device: &DeviceShared,
    ) -> Result<SemaphoreType, crate::DeviceError>;
}
