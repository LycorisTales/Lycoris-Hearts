# App tests

Unit tests live in `tests/unit/` and are included through `#[cfg(test)]` modules,
so they can exercise private code without entering production builds.

Run the portable app suite with `cargo test -p lycoris-app --lib`. Source-backed
tests use explicit inputs. Tests marked `#[ignore]` must be selected with a test
name filter and `-- --ignored`; their ignore reason names the required inputs.
Optional source comparisons skip when their input environment variable is unset.
A configured missing or malformed input fails the selected test.

| Variable | Purpose |
| --- | --- |
| `LYCORIS_GAME_PATH` | USA game source for playback, field routes, equipment, and live actor comparisons. |
| `LYCORIS_GAME_SOURCE` | USA game source for window and camp rendering tests. |
| `LYCORIS_USA_ISO` | Alternate explicit source input for the audio, message, item, camp, party, and warp artwork checks. These checks prefer `LYCORIS_GAME_SOURCE` where supported, then `LYCORIS_GAME_PATH`, then this variable. |
| `LYCORIS_JAPAN_ISO` | Japanese source for the ignored Save/Load text adapter test. The matching English test requires `LYCORIS_USA_ISO` directly. |
| `LYCORIS_APP_REFERENCES` | Directory of externally supplied reference fixtures, with the layout below. |
| `LYCORIS_APP_TEST_OUTPUT` | Explicit destination for optional camp PNG captures; required by the ignored window capture tests. Window captures create a unique subdirectory on each run. |
| `LYCORIS_TEST_TEKTON_FONT` | Explicit Tekton Pro font file for the source-backed Status atlas-reuse and CPU composition diagnostic; also requires a configured game source. |
| `LYCORIS_FIELD_TEST_TICKS` | Optional tick limit for the two walked-route tests. |
| `LYCORIS_MOVEMENT_OUT` | Required output directory for the ignored movement save/restore capture test. |
| `LYCORIS_COMPLETED_SAVE` | Explicit native save file with the completion flag set, used by the ignored title-menu navigation test. |

The game source can be a supported image or extracted source directory. No test
searches the workspace for these inputs. Keep reference assets outside the
published repository. Only fixtures needed by the selected tests must exist.

```text
LYCORIS_APP_REFERENCES/
  routes/
    map754-test-route.json
    map740-exit2-test-route.json
  equipment/
    personal.bin
  message-box/
    eeMemory.bin
  messages/
    dialogue/
      eeMemory.bin
    states/
      <case>/
        eeMemory.bin
  display-options/
    4x3/
      eeMemory.bin
      camera.json
    16x9/
      eeMemory.bin
      camera.json
  live-actors/
    world.json
    camera.json
    excluded-content.mask.json
  camp/
    eeMemory.bin
    facts.json
  window-art/
    native-visual-inputs/
      manifest.json
      <stem>.player.bin
      <stem>.seller.bin
    references/
      <stem>.png
```

Route JSON supplies authored waypoints and contact/entry positions. The first
route requires `waypoints`, `grid`, `return_stand`, and `door_stand`; the second
requires `waypoints`, `grid`, `map`, `exit`, `destination`, `contact_position`,
`contact_target`, and `destination_stand`.

`equipment/personal.bin` is a complete personal record used only to select a
reference inventory and model. The memory files are external EE memory captures:
an open retail message box, a matched 4:3/16:9 display pair, and a camp inventory.
Each display camera report includes a finite positive `aspect_27c`. Live actor
reports and the mask describe the same captured scene; the mask must contain
`excluded_content_1` for a 640-by-224 frame.

`messages/dialogue/eeMemory.bin` is a dialogue capture containing the cursor,
nameplate, and message sprites compared by the message tests. `messages/states/`
contains one or more named captures used to check inactive balloon and portrait
state. A configured capture collection must be nonempty and every case directory
must contain a readable memory file.

`camp/facts.json` contains the decoded capture's `party` rows and a `config_hex`
string encoding exactly 0x870 bytes. The window manifest is a nonempty array of
cases whose `stem` selects the accompanying personal records and reference PNG.
Stems use letters, digits, spaces, hyphens, or underscores.

Configured GPU comparisons fail if no adapter is available. Optional PNG outputs are diagnostic
artifacts; the tests' geometry, state, and image-difference assertions determine
success.
