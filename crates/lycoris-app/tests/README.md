# App tests

Unit tests live in `tests/unit/` and are included through `#[cfg(test)]` modules,
so they can exercise private code without entering production builds.

Run the portable app suite with `cargo test -p lycoris-app --lib`. Source-backed
tests use explicit inputs. Tests marked `#[ignore]` must be selected with a test
name filter and `-- --ignored`; their ignore reason names the required inputs.
Optional source comparisons skip when their input environment variable is unset.
A configured missing or malformed input fails the selected test.

Rendering performance regressions include
`scene_pass::tests::map166_wall_fade_reaches_retained_colours_without_rebuilding_geometry`
(requires `LYCORIS_GAME_PATH`) and the ignored `scene_pass::gs_blend_tests::`
GPU suite (`LYCORIS_GS_BLEND_BACKEND=dx12` or `vulkan`). The latter checks
overlapping alpha/depth dependencies at both one and four samples, including
nonconsecutive triangles and separate submissions that can safely share a
destination snapshot.
Source captures can use `LYCORIS_RESEARCH_FEEDBACK_BASELINE=1` for independent
full-target, per-triangle feedback and `LYCORIS_RESEARCH_OVERLAY_REFERENCE=1`
for one draw per overlay quad. These comparison switches exist only in tests.
Measure ordinary game cadence without screenshot capture, which synchronously
reads back the GPU and can introduce its own frame stalls.

Map visibility regressions include `retained_fountain_visibility_matches_rebuilt_geometry`
and `fountain_map_supports_retained_camera_visibility` (both require
`LYCORIS_GAME_PATH`). They check the USA map 404 package against the former
visibility rebuild, including hiding every node and restoring the full scene.
`additive_offscreen_rejection_preserves_samples` in the GPU suite checks exact
stored samples, overlapping additive primitives, and nonzero index offsets.
Visible additive triangles retain individual draw calls on affected DX12
adapters; only proven empty footprints are skipped.
For cadence measurements, disable `LYCORIS_UPLOAD_PROBE`, `LYCORIS_LAYOUT_PROBE`,
`LYCORIS_SCENE_TIMING`, and `LYCORIS_SCENE_PASS_PROBE`: their detailed per-frame
logging can itself cause stalls. Use those probes separately to attribute work.

Transition regressions cover ordered field snapshots, full-queue backpressure,
map-name overlay waits, audio-gated collection, and movie handoff after both
same-Run and earlier opaque fades. These run in the ordinary app unit suite.
Field playback retains each frame through preparation and presentation; its
six-snapshot mailbox stops Run before a slow consumer can fill tick history.
It does not wait for every ordinary fade endpoint to paint before producing
the next Run. Explicit capture holds and movie surface handoffs still wait.

For live transition timing, use the cadence and audio-worker probes with a
declared pad route. `LYCORIS_BGM_WORK_PROBE=1` additionally separates music-job
admission, execution and completion time. SAC ring-hash caching is covered by
the formats unit suite and the `playtest_bgm_work` source tests in the
session-assets `suite` target; the latter require `LYCORIS_USA_ISO` and
`-- --ignored --test-threads=1`.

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
an open in-game message box, a matched 4:3/16:9 display pair, and a camp inventory.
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
