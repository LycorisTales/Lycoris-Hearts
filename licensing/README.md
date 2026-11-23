# Third-party notice inventory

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

Some crate archives omit the repository-level license files.
[`upstream/`](upstream) contains copies retrieved at the revision recorded in
each crate's `.cargo_vcs_info.json`. [`sources.json`](upstream/sources.json)
records their pinned URLs and SHA-256 hashes; the generator validates each copy
before including it. The ANGLE license uses the submodule revision pinned by
the khronos_api repository. New dependency versions may require new
revision-pinned supplements.

The egui font inventory also reads copyright, trademark, and license names
from the bundled TTF name tables. Its source-font texts include the Hack /
Bitstream Vera notices in addition to the OFL, Ubuntu, and emoji MIT terms.

## Release bundles

The dependency inventory does not determine which DLLs or external programs
will be included in a release. Any bundled DXC, Microsoft/native runtimes,
other fonts, or separately sourced assets need their own exact
redistribution inventory. FMV playback uses the in-tree MPEG-2 decoder and
needs no external program. No complete release-bundle audit is implied.
