# Render tests

`tests/unit/` contains private unit tests linked from their source modules.
`suite.rs` registers the integration tests. Synthetic tests need no game files
or graphics device.

Source-backed tests use an explicitly configured `LYCORIS_GAME_PATH` (an ISO or
extracted source directory). The font atlas test also accepts
`LYCORIS_GAME_SOURCE` or `LYCORIS_USA_ISO`. Optional outline-font tests use fonts
installed in the operating system's normal font directories.
