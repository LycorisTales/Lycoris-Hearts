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

These changes affect files under src/dx12 and related graphics diagnostics.
This notice accompanies the modified source and generated third-party notices.
