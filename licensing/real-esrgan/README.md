# Real-ESRGAN upscaling model

The texture upscaler in
[`crates/lycoris-app/src/upscale.rs`](../../crates/lycoris-app/src/upscale.rs)
runs the `realesr-animevideov3` x4 network of Real-ESRGAN, copyright (c) 2021
Xintao Wang, under the BSD 3-Clause license reproduced in
[`LICENSE`](LICENSE).

The network's weights are bundled unmodified, as the Real-ESRGAN project
distributes them for its ncnn executable:

- File: [`crates/lycoris-app/assets/upscale/realesr-animevideov3-x4.bin`](../../crates/lycoris-app/assets/upscale/realesr-animevideov3-x4.bin)
- SHA-256: `548a36f9c3f4ab8da56cd3b13badf23968bee207b396dad14d04b830e5f2ab2d`
- From `models/realesr-animevideov3-x4.bin` in
  <https://github.com/xinntao/Real-ESRGAN/releases/download/v0.2.5.0/realesrgan-ncnn-vulkan-20220424-macos.zip>

Pinned upstream release: `v0.2.5.0`

License:

- <https://github.com/xinntao/Real-ESRGAN/blob/v0.2.5.0/LICENSE>

Only the weights are taken. The code that reads them and runs the network is
original to this project; no Real-ESRGAN or ncnn code is included. This file
and `LICENSE` must remain with source distributions; the license notice is
also included in the root
[`THIRD_PARTY_LICENSES.md`](../../THIRD_PARTY_LICENSES.md) for binary
redistribution.
