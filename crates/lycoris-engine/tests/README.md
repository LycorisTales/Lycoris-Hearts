# Engine tests

The default suite uses synthetic fixtures. `tests/unit/` contains tests that
need private implementation access; the integration modules beside this file
exercise the public API through `suite.rs`. Unit test modules are compiled only
for tests and are not part of release builds.

```powershell
cargo test -p lycoris-engine
```

## Optional reference comparisons

Tests that compare captured state are ignored by default. Set
`LYCORIS_ENGINE_REFERENCES` to a directory containing the required cases, then
run the particular ignored test by name:

```powershell
$env:LYCORIS_ENGINE_REFERENCES = 'D:\test-data\engine'
cargo test -p lycoris-engine live_rig_hangs_from_the_head_look_chain -- --ignored
```

Missing files fail an explicitly selected reference comparison. Tests do not
search this repository, a developer's home directory, or neighboring projects
for captures. The private reference files are not supplied with the source.

Each captured-memory case contains `eeMemory.bin`:

| Case directory | Compared behavior |
|---|---|
| `scene-animation` | Animation switching, blending, head look, and hair dynamics |
| `walk-finished` | Movement completion and floor following |
| `head-look` | Live skeleton anchor transforms; also requires `LYCORIS_GAME_PATH` |
| `gaze-target`, `gaze-idle` | Eye and head direction controls |
| `command-ui` | Text slot layout, font widths, and character parameters; some checks also require `LYCORIS_GAME_PATH` |
| `fog-animation` | Fog colour interpolation |
| `sprite-fire`, `sprite-title` | Particle sprite selection |
| `rail-camera`, `rail-camera-wide` | Camera projection and live character placement |
| `scripted-camera`, `scripted-fade` | Scripted placement and dialogue state |
| `field-two-actors`, `equipped-actors`, `interior-player`, `night-field`, `title-scene`, `single-player`, `single-title-actor` | Live-world and message-state decoding |
| `battle-start-gain-control`, `jack-attacking`, `jack-square-attack`, `win`, `game-over` | Combat Status2 formulas and attack-effect borrowed status, with executable-qualified DEBUG layouts |

The combat comparison uses the `eeMemory.bin` member from each corresponding
Combat States archive. The supplied captures boot a USA disc but contain the
DEBUG executable; the test verifies instruction signatures before following its
battle pointers. Run it explicitly with all five case directories available:

```powershell
cargo test -p lycoris-engine --lib captured_status2_matches_usa_rules_in_debug_combat_states -- --ignored
```

The reference root can also contain:

| File | Used by |
|---|---|
| `rail-camera/camera.json` | Camera projection comparison |
| `rail-camera/mask.json` | Expected character screen region |
| `skill-effects.bin` | All-rank skill effect installation and reconstruction |
| `native-save.bin` | Native save loading and storage round trip |

Game-source comparisons use their named environment input, usually
`LYCORIS_GAME_PATH` or `LYCORIS_GAME_SOURCE`. Each ignored test's reason lists
its required inputs. Reference comparisons check known captures, so a different
save or capture of the same scene can have different expected state.
