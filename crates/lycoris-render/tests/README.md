# Render tests

`tests/unit/` contains private unit tests linked from their source modules.
`suite.rs` registers the integration tests. Synthetic tests need no game files
or graphics device.

Source-backed tests use an explicitly configured `LYCORIS_GAME_PATH` (an ISO or
extracted source directory). The font atlas test also accepts
`LYCORIS_GAME_SOURCE` or `LYCORIS_USA_ISO`. Optional outline-font tests use fonts
installed in the operating system's normal font directories.

## Optional reference captures

Memory comparisons additionally require `LYCORIS_RENDER_REFERENCES` to name a
reference-data directory. No workspace folders are searched automatically.
An unset variable skips these comparisons; once configured, missing, malformed
or mismatched captures fail the affected tests.

Each capture is stored as `states/<case>/eeMemory.bin`, containing exactly
32 MiB of emulated memory. Fog cases also need `states/<case>/camera.json` with
the captured camera's hexadecimal `camera.address`. These files are local test
inputs and are not distributed with the project.

| Cases | Comparisons |
| --- | --- |
| `map-006-day`, `map-001-day`, `map-754-day`, `map-312-day` | Fog and clear colour |
| `map-006-event`, `map-006-fade`, `map-312-wide`, `map-001-night`, `map-490-title` | Fog and clear colour |
| `map-006-event-early`, `map-006-event-late`, `map-754-gate` | Object animation matrices |
| `map-500-gate`, `map-754-gate`, `map-163-door`, `map-006-event-late` | Object culling |
| `map-312-day`, `map-006-event` | Character hierarchy and animation binding |

The captures must match the state parameters in each test, including map,
animation frame and camera values. Arbitrary captures of the same map are not
interchangeable. Run only the relevant test filter when supplying a partial
reference collection.
