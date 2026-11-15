# Local modifications

This is a modified copy of wgpu-hal 30.0.1, licensed under MIT OR Apache-2.0.
The upstream copyright and both license texts remain in LICENSE.MIT and
LICENSE.APACHE. Upstream: https://github.com/gfx-rs/wgpu
Lycoris Tales uses the MIT option for this vendored package.

Lycoris Tales modifies the DirectX 12 backend to reset output-merger attachment
bindings at affected NVIDIA multisample blending draw boundaries. It also adds
graphics acquisition and presentation diagnostics, with project-specific
environment variables and labels. Shader-visible descriptor heaps remain bound
between passes to avoid redundant heap changes and pipeline flushes during
destination-feedback rendering. These local changes retain the package's
MIT OR Apache-2.0 licensing; the project license does not replace it.

Lycoris Tales modifies the Vulkan backend's texture creation (`src/vulkan/device.rs`,
`create_texture`): images with a colour-target or depth-stencil usage take a
dedicated device-memory allocation instead of a share of a suballocated block.
On an NVIDIA GeForce GTX 970 (driver 581.42) the first render target bound into
a block that the allocator had released and allocated again kept no contents.
`LYCORIS_VULKAN_SHARED_ATTACHMENTS=1` restores the upstream behaviour for
diagnosis.

Lycoris Tales modifies the Metal backend's texture (`src/metal/mod.rs`,
`device.rs`, `surface.rs`): a texture acquired from a surface keeps a
reference to its drawable, returned by `Texture::raw_drawable`, so the game's
cadence probe can learn when each frame reached the screen. Other textures
hold none.

Lycoris Tales lets a surface hold each vsynced frame on screen for a whole
number of refreshes, so 60 Hz frames on a 120, 180 or 240 Hz display all stay
up equally long. `dx12::Surface::set_present_interval` sets the FIFO
SyncInterval (1 to 4). `metal::Surface::set_minimum_present_duration` presents
through `presentDrawable:afterMinimumDuration:` / `presentAfterMinimumDuration:`.
`vulkan::Surface::set_present_hold` (`src/vulkan/mod.rs`, `adapter.rs`,
`instance.rs`, `swapchain/mod.rs`, `swapchain/native.rs` and the new
`swapchain/pacing.rs`): when the device offers `VK_KHR_present_id` and
`VK_KHR_present_wait` with their features, both are enabled at device creation
(even when no hold is set); each held present carries a `VkPresentIdKHR` id, a
per-swapchain thread polls those ids to learn when each frame reached the
screen, and the next present sleeps until just past the refresh that lands it
the held number of refreshes after the frame before. On Android,
`VK_GOOGLE_display_timing` is enabled when available and held presents ask for
a display time worked out from earlier frames instead. All three default to
upstream behaviour.

These changes affect files under src/dx12, src/vulkan, src/metal and related graphics diagnostics.
This notice accompanies the modified source and generated third-party notices.
