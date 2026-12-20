# Licensing and third-party notices

Lycoris Tales is distributed under the [GNU General Public License, version 3
only](../LICENSE) (`GPL-3.0-only`). This covers the combined program and
original contributions to which the contributors can apply these terms.

## Licensing history

Earlier revisions of the project used the [Unlicense](https://unlicense.org/)
and later [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/).
This repository's history was rewritten to omit those project-wide declarations
before adopting GPLv3. The change does not revoke prior permissions or restore
rights that were waived. The absence of a license file in a rewritten revision
does not establish the terms of the original revision.

## Separately licensed material

The Play! adaptation, the Real-ESRGAN upscaling model
(see [`real-esrgan/README.md`](real-esrgan/README.md)), vendored wgpu-hal,
Cargo dependencies, bundled dependency fonts, and Rust standard library retain
their own licenses.

The app icon art (`platform/icons/`, and the `platform/windows/lycoris.ico`
built from it) and the startup splash image
(`crates/lycoris-app/assets/startup-splash.jpg`) are CC0 1.0.

[`THIRD_PARTY_LICENSES.md`](../THIRD_PARTY_LICENSES.md) at the project root
contains the collected full Cargo, Play! and Real-ESRGAN license texts with a
package-to-text index. Duplicate texts are printed once and referenced by
SHA-256. [`dependencies.json`](dependencies.json) records the versions,
declared terms, source notice names, text hashes, and coverage. Keep
[`rust/COPYRIGHT-library.html`](rust/COPYRIGHT-library.html) with binary
distributions as well; it reproduces the installed toolchain's complete
standard-library notices.

## Regenerating

Generate or verify the current Windows inventory from the project root:

```sh
python tools/license-notices.py
python tools/license-notices.py --check
python tools/test_license_notices.py
```

The script requires Python 3.10+, Cargo, the pinned Rust toolchain, and the
locked dependency sources already cached locally. It uses `CARGO_HOME` when
set, otherwise the project `.cargo-local` cache when that directory exists.
It runs `cargo metadata` with `--locked --offline`; it does not compile or make
network requests. `--check` does not change generated files and fails if the
checked-in results are stale. Missing notice records also cause failure.

The default target is `x86_64-pc-windows-msvc`, with the workspace's default
features. Build and development dependencies are included conservatively.
Use `--target` for a different target and refresh notices when dependencies,
features, or the toolchain change. Enabled non-default features require an
equivalent metadata graph update in the generator before packaging.

## Upstream supplements

Some crate archives omit repository-level license files.
[`sources.json`](upstream/sources.json) maps exact crate versions to copies in
[`upstream/`](upstream). The generator verifies each copy against its pinned
SHA-256 hash. Check those mappings when updating dependencies. Some packages
share a notice across revisions. For example, objc2-foundation 0.3.2 uses
the MIT declaration from its release revision and the full MIT text from
a later upstream revision. The ANGLE license uses the submodule revision
pinned by the khronos_api repository.

The generator extracts W3C licenses and short notices from winit and
cursor-icon, and FreeBSD notices from libm's exp2 and exp2f implementations.
On Linux it also reads Wayland XML copyright blocks and the license texts
referenced by Plasma protocols. Rust source filenames such as `copying.rs`
do not count as standalone license files.

The egui font inventory also reads copyright, trademark, and license names
from the bundled TTF name tables. Its source-font texts include the Hack /
Bitstream Vera notices in addition to the OFL, Ubuntu, and emoji MIT terms.

## Release bundles

Keep `LICENSE`, `THIRD_PARTY_LICENSES.md`, `licensing/dependencies.json` and
`licensing/rust/` together. Generate each target's inventory immediately
before staging it, since the next target overwrites the same output paths.
The links for Play! and Real-ESRGAN point to the full texts inside the
generated Markdown so they work offline.

The dependency inventory does not determine which DLLs or external programs
will be included in a release. Any bundled DXC, Microsoft/native runtimes,
other fonts, or separately sourced assets need their own exact
redistribution inventory. FMV playback uses the in-tree MPEG-2 decoder and
needs no external program. No complete release-bundle audit is implied.
