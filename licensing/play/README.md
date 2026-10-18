# Play! GS address helpers

The GS memory address helpers in
[`crates/lycoris-formats/src/gs_tables.rs`](../../crates/lycoris-formats/src/gs_tables.rs)
are adapted from Play!, copyright (c) 2006-2026 Jean-Philip Desjardins,
under the BSD 2-Clause license reproduced in [`License.txt`](License.txt).

Pinned upstream revision: `83700b2c31e593bc94e845b4b31b797be84dda59`

Source files:

- <https://github.com/jpd002/Play-/blob/83700b2c31e593bc94e845b4b31b797be84dda59/Source/gs/GsPixelFormats.cpp>
- <https://github.com/jpd002/Play-/blob/83700b2c31e593bc94e845b4b31b797be84dda59/Source/gs/GsPixelFormats.h>

License:

- <https://github.com/jpd002/Play-/blob/83700b2c31e593bc94e845b4b31b797be84dda59/License.txt>

The Rust adaptation retains the upstream addressing layout and calculates
column offsets through helper functions. This file and `License.txt` must
remain with source distributions; the license notice is also included in the
root [`THIRD_PARTY_LICENSES.md`](../../THIRD_PARTY_LICENSES.md) for binary
redistribution.
