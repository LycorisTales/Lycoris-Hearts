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

These changes affect files under src/dx12, src/vulkan, src/metal and related graphics diagnostics.
This notice accompanies the modified source and generated third-party notices.
