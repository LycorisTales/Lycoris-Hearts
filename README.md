# Lycoris Tales

A Windows-first Rust game runtime, asset viewer, and command-line toolset.
The project is under active development; gameplay and compatibility are incomplete.

## Build and run

Rust 1.98.1 is pinned in `rust-toolchain.toml`. The workspace uses Cargo's
lockfile and includes a patched graphics dependency in `vendor/`.

```powershell
cargo build --workspace --locked
cargo run -p lycoris-app --bin lycoris-game --locked -- --game-path 'C:/path/to/game.iso'
cargo run -p lycoris-app --bin lycoris-viewer --locked
cargo run -p lycoris-cli --locked -- status
```

The game accepts an ISO image or an extracted data directory through
`--game-path`. Source data is supplied separately and is not included in this
repository. The startup splash is embedded in the executable.
Without a selected game, choose **Load Game** on the splash to open an ISO.
**Remember** opens that game automatically next time. Use `--game-path` for an
extracted data directory, or remember an ISO/folder under
**Settings → Application → Startup** for a future boot.

On an existing checkout with the local dependency cache, use:

```powershell
$env:CARGO_HOME = Join-Path (Get-Location) '.cargo-local'
$env:RUST_MIN_STACK = '33554432'
cargo test --workspace --locked --offline
```

The larger test-thread stack accommodates the runtime-state fixtures on Windows.
Tests that need local source data or captures skip when their inputs are absent.
Set `LYCORIS_GAME_PATH` to opt into source-backed checks. Local research,
captures, data, build output, and archives are excluded by `.gitignore`.

## Controls

F1 opens the shared settings menu; camp and startup also provide Settings.
New Game opens initial settings before starting. End saves valid changes;
Back offers Save Changes, Discard Changes, or Keep Editing when needed.
The Screen, Sound, Controls, Game, and Application tabs share one draft.
Display changes have a 15-second Keep/Revert preview.

F11 toggles fullscreen. Keyboard controls include arrows, Z/X/A/S, Q/E, 1/R,
F/G, Enter, and right Shift. I/J/K/L and the numeric keypad provide digital
stick input. Controls offers Simple PS2 mapping and Advanced contextual
bindings. See [Settings](docs/gameplay/settings.md) and
[Controllers](docs/gameplay/controllers.md) for navigation and defaults.

For an exploratory playtest, run `.\target\release\lycoris-game.exe --playtest`
from the project root.
F7 starts/stops recording and F8 marks a moment for investigation. The recorder
collects distinct accuracy issues, remembers existing evidence, and saves bounded
replay captures with the matching executable. See
[Playtest recording](docs/gameplay/playtest-recording.md).

Latest repair build: [Playtest3-Fixes-2026-10-03.zip](release/Playtest3-Fixes-2026-10-03.zip).
See the [Playtest 3 issue status](docs/gameplay/playtest3-fixes.md) and
[delivery receipt](docs/private/playtest3-2026-10-02/receipt.md) for verified fixes
and remaining limits. Normal rendering retains 1280×720 with 4× MSAA; unfinished
native display-history work is not enabled in this release.

Start pauses eligible gameplay with the original animated sign and reduced
audio volume. Pause admission follows the USA game: title, camp, active movies,
and blocked transitions retain their original input behavior.

The temporary `step2-debug` feature is enabled by default, including in release
builds. Processing status starts on in the field. Select opens its native debug
menu during eligible gameplay. Use the
D-pad to navigate, Left/Right or L1/R1 to change pages, Cross to select, Circle
to cancel a number editor, and Select to close. Numeric editors use Up/Down;
hold R1 for tens or R2 for hundreds. The menu includes processing status,
field/camera controls, clock controls, script controls, the selected native
parameter editors, and event flag/value checkers. Entries fill fourteen rows
per page. Free camera includes the native target marker and contextual camera
text; processing status includes FieldStep during field transitions. See
[Native pause and debug tools](docs/gameplay/native-pause-debug.md) for controls
and source evidence. The original inert healing callbacks are omitted.
Build without this temporary tooling using
`cargo build -p lycoris-app --release --locked --no-default-features`.

The default window uses a 16:9 presentation and honors saved display choices.
Graphics startup tries Direct3D 12
and falls back to Vulkan. The game and viewer accept `--backend dx12` or
`--backend vulkan` for an explicit choice on that launch. The game coalesces
interactive window resizes and suspends rendering at zero size. Reported GPU
failures stop rendering and write `diagnostics/graphics-*.log` in the application
configuration directory, including adapter/driver details and recent surface events.

Application settings are stored in the `Lycoris Tales` configuration directory
(`%APPDATA%\Lycoris Tales` on Windows). Saves use `.lycorissave` files under
`saves/eng` or `saves/jpn`, selected from the game source. `--save-dir` changes
the parent save directory and retains those language subfolders. Development
state snapshots use `.lycostate`.

Existing settings are read from the previous `lycoris-tales` directory when a
replacement has not yet been saved. Existing save files are not moved automatically;
older English saves belong in the new `saves/eng` directory.

## Workspace

`crates/` contains the runtime, parsers, rendering, audio, asset services, viewer,
and CLI. `test-support/` contains shared integration-test registration checks.
Third-party source and runtime notices are recorded in `THIRD_PARTY_LICENSES.txt`.

## Tests

Test implementations live under each crate's `tests/` directory. Unit tests in
`tests/unit/` are linked through test-only module declarations so they can check
private behavior without exposing it in the public API. Integration suites test
the public interfaces and interactions between components.

Run the workspace tests with `cargo test --workspace --locked`. On Windows,
set `$env:RUST_MIN_STACK = '33554432'` for the large runtime-state fixtures.
To narrow a run, select a crate and a behavior, for example:

```powershell
cargo test -p lycoris-audio --locked sac_tables
cargo test -p lycoris-engine --locked equipment
```

Keep tests that protect observable behavior, malformed-input handling, or a
specific regression. Avoid tests that merely repeat a constant, match source-code
spelling, or export research data without checking a result. Tests must use
synthetic inputs or explicitly configured external fixtures and temporary output
directories; they must not depend on a developer's files or modify user settings.

## License

Third-party components retain their own terms. The GS pixel-addressing implementation
adapted from Play! uses BSD-2-Clause; the patched `wgpu-hal` dependency retains its
MIT/Apache-2.0 licenses. See `THIRD_PARTY_LICENSES.txt` for the applicable notices,
including dependencies and bundled UI fonts. Include that file and `licensing/rust/`
with distributed builds. Regenerate and verify notices after dependency changes with
`python tools/license-notices.py` and `python tools/license-notices.py --check`.

User-supplied game files, extracted data, and local captures are outside this license.

## Audio reference tables

SAC playback loads validated decoder tables from the selected game source and caches
the parsed tables in memory. Extracted data directories also need their boot executable
or an explicit set of previously extracted tables. Decoder tables are not embedded
in the application or stored in this repository.

For standalone SAC files, provide `--game-path`, or extract the tables once into a
local directory and pass the three files with `--tables`:

```powershell
cargo run -p lycoris-cli --locked -- sac-extract-tables --game-path 'C:/path/to/game.iso' docs/private/sac-tables
cargo run -p lycoris-cli --locked -- sac-decode input.sac output.wav --tables docs/private/sac-tables/pass1.bin docs/private/sac-tables/idct.bin docs/private/sac-tables/pass3.bin
```

The extractor never overwrites existing table files. Keep extracted tables local;
the example directory is ignored by Git.
