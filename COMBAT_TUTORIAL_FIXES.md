# Combat tutorial and Volty repair log

## Resume here

- User requested **no subagents** because usage is low. Work is performed by the root agent only.
- Branch: `combat-system`; starting commit: `8c877d81bf1c2513fb42524d7e5a6b9eb5ffe595`. The same commit is backed up at `origin/combat-system` in `LycorisTales/Lycoris-Tales`.
- Source workspace: `C:/Users/ht/.codex/worktrees/a098/Radiata Rust`. Do not edit the separate main/performance checkout.
- Native USA code is the authority; older research and the friend's port are references. Do not add tutorial-specific guesses or old-state compatibility branches.
- User owns full battle playtesting. Use focused native-source/component checks and bounded diagnostics here.
- Existing untracked playtest folders, symbols and data belong to the user. Preserve them.
- Current phase: counter/order getters, controller handoff, authored AI selection, debug-map script retirement and polar knockback implemented and reviewed. Full engine suite and bounded original-source Jarvis music check pass.
- Optimized build and command-line startup check passed. This log is included in the source checkpoint. On interruption, inspect `git status --short --branch` and the latest commit before resuming checkpoint/push work; the final Git result is recorded in this chat's tool output.

## Reported issues to resolve

1. Ganz attack tutorial falsely enters the attacked-Ganz branch when Jack should attack the treeman; loops after control returns.
2. Jarvis tutorial starts with correct BGM, then changes to apparent field music.
3. Jarvis tutorial accepts the attack-enemy command but does not advance.
4. Gerald Link tutorial lets Jarvis/Daniel attack immediately when they should wait.
5. Gerald tutorial requires equipping a Link through Camp, but Camp cannot open after control is returned.
6. Debug-room Ganz/Jarvis tutorial entry refuses EVD0x18/P24 near byte0x730: field effect context required; battle owner unowned.
7. Volty Blast hits fail to knock the character back.

## Evidence and actions

### Initial inspection

- Confirmed clean tracked source at snapshot20; only the existing untracked playtest/data files are present.
- Read current implementation status and the combat implementation brief. Relevant tutorial scripts are battle event files0x8005 (Ganz),0x8006 (Jarvis),0x8007 (Gerald), tied to events500,506,513. This comes from the research's configure-battle census and must be checked in actual scripts.
- Found the exact P24 refusal in `crates/lycoris-engine/src/world/status_effects.rs::require_field_effect_context`: it rejects task4 readiness4 or config flag220, before deciding whether a native battle effect owner is available. Need to inspect callers and USA dispatch before changing it.
- Found knockback production in `combat/collision.rs` and an existing inertia regression. Need to trace Volty Blast action/movement consumption, not assume damage calculation alone is wrong.
- `references/Combat States` is absent from this worktree; the existing reference states are in `C:/Users/ht/Desktop/Radiata Rust/references/Combat States`. Read-only use is available there.
- `docs/combat_system/IMPLEMENTATION_PROGRESS.md` still labels the former branch name; actual Git branch is `combat-system`.

### Native script extraction and first concrete causes

- Created ignored investigation helpers under `artifacts/combat-playtest-21/`: `rsdis_local.py` reads the original USA ELF segments from `C:/Users/ht/Desktop/rs_elf/eng`; `extract_tutorials.py` reads the original game ISO without modifying it. Extracted events 0x8005/0x8006/0x8007 (Ganz/Jarvis/Gerald), 500/506/513 into `scripts/`, including byte offsets, raw EVD and a SHA manifest. The helpers import existing research tooling from the separate main checkout read-only.
- **Confirmed missing native script parameters:** `WorldHost::character_parameter` has no implementation for 10 (guard count), 11 (damage count), 70 (permanent tactic), or 71 (formation). These are battle virtual calls, not personal-record properties; the existing fallback does not supply them. Returning an unowned result makes the tutorial conditions depend on continuation assumptions.
- Ganz event0x8005/script2 resets Ganz's own damage counter and treeman1139/instance100's counter, then checks Ganz !=0 for the reprimand and tree >=5 for success. The engine already counts victim-specific hits, but the script cannot read/reset them. USA2893F0/2894F0 resolve an active battle actor at task4 readiness4 and call Param virtuals108/10C (damage setter/getter) and110/114 (guard). Standard USA3AE150..3AE184 stores/reads raw u32 fieldsB4/B8.
- Jarvis event0x8006/script3 waits until character20's permanent tactic (parameter70) equals1. USA startup PMF32DF60 binds parameter70 to286690; its getter calls active Param.vt164, then reads tactic-history+14. The existing order is already stored by the engine; this read is missing.
- Gerald event0x8007/script2 explicitly permits Camp: Jack control halt mask80000AF7 leaves bit400 clear. Native Pad::Process (USA3A3300, Camp arm3A4118) also requires usable items, no active formation, and public action status1 or2. Native StartCamp3CEDF0 requires BattleLoop, as the port already does. Keep these guards; find the mismatched action/control state instead of bypassing them.
- Gerald's opening script sends Action message2/payload1 to Gerald, Jarvis and Daniel. The same action-message path may explain their early attacks and Jack's Camp refusal; this is under investigation, not yet a proven cause.
- Parameter71 is USA2864D0 (startup PMF32DF70). It requires a ready battle task, getter mode, queried actor Action.vt94 true, then finds that actor's same-team leader and reads the leader's Action.vt14C formation ID. It is not simply a read of the queried actor's formation.
- **P24 caller clarified:** opcode18 is party membership mutation. `world/party.rs::apply_party_mutation` unconditionally uses `require_field_effect_context` when equipment effects exist. Native AddParty2773B0 calls SetItemEquipmentSpecialEffect2DFA70; trace its battle dispatch before repairing this caller. Do not globally remove the field-effect guard.
- Volty investigation: collision already emits polar inertia, consumed in `battle_actors.rs::battle_polar_inertia`; existing regression checks event production only. Need to verify the resulting damage motion and actual movement over subsequent ticks.
- No source repairs or new tests have been run yet. Next: finish active-plugin getter semantics, implement and test these script paths, then investigate action message2, party equipment dispatch, music ownership and Volty movement.

### First repairs and Gerald entry evidence

- Implemented generic battle script parameters10/11/70/71 in `world/battle_script_aux.rs`, dispatched by `WorldHost`. Base/Shot counter setters remain no-ops and getters return0, verified against their USA vtables and39DAA0..39DAD4. Tactics reads use the existing active Standard permanent-history owner. Formation reads follow the subject's membership and same-team leader; a formation-specific regression is still pending.
- Added interpreter regressions in `tests/unit/world/battle_chara_getters.rs`: Ganz's inverted condition with independent victim counts; EVD resets for both damage and guard counters; task/plugin gates and raw u32 values; Jarvis's permanent Attack Enemy history despite a different temporary command. These use the actual tutorial parameter operands with small branch/result substitutions to avoid requiring full dialogue assets.
- The first compile caught a nested-module visibility error in the new helper. Corrected to `pub(in crate::world)`. The subsequent focused run passed all8 tests. Existing unrelated warnings remain; no source test failures in that run.
- Extracted map994/script195 (debug-room tutorial launcher) and map490 scripts. The reported opcode18 at byte730 is exactly the debug script's protected AddParty(Jarvis20), before its battle-mode request. Need inspect why battle context is already visible there, as well as route party effects correctly for actual battle calls.
- User clarified Gerald was started from the debug room, and confirmed on console that Jack can move and open Camp at the Link-equipping step. Port refuses both. This is a shared control-handoff problem, not merely the Camp UI.
- Rejected earlier Action message2 hypothesis: USA39E030 calls Action.vt74, SetProhibitConversationMode; the existing implementation is correct for this message.
- **Confirmed AI selector omission:** debug994/195 supplies order+0A=2 to Gerald/Jarvis/Daniel. USA ComThink::Activate3A1990 passes this signed halfword to `_LoadStart3A1850`. The port instead chooses file0 if present, else1, ignoring order+0A entirely. Fix must honor authored selection (including native -2 = no engine), without hardcoding the tutorial.
- **Confirmed stale action animation capability:** USA MotionController::IsCanInterrupt3918D0 reads the live Loader.GetAnimType. The port caches this in ActionState, recreates ActionStandard with type0 when a script switches back from ActionBase, and only copies the loader type during a fresh loader attachment. Existing loaded actors skip that path. Repair the recreation/attachment binding so move/idle/Camp status can recover.

## Validation ledger

- `cargo fmt --all`: completed; only intended tracked files changed.
- `cargo test -p lycoris-engine --lib battle_chara_getters -- --nocapture`: **8 passed**, 0 failed (debug profile). Log: `artifacts/combat-playtest-21/getter-tests.log`. The initial failed compile and visibility correction are recorded above.
- `cargo test -p lycoris-engine --lib tutorial_ -- --nocapture`: **3 passed**, 0 failed. Log: `artifacts/combat-playtest-21/tutorial-tests.log`. Tests cover the loaded Jack controller recreation, authored ComThink selection, and counter reset. The controller test sends the tutorial's actual halt mask and verifies both Camp and movement after the action handoff.
- `cargo test -p lycoris-engine --lib`: **2,256 passed**, 0 failed, 27 ignored. Log: `artifacts/combat-playtest-21/engine-tests.log`. This includes the formation getter, map-script retirement and polar launch regressions. The preceding run failed only because the formation fixture left both actors on team1 while testing wrong-team behavior; it now declares team0 explicitly.
- Replay transcript version increased79→80 for the changed simulation behavior. Ordinary game-save layout and BGS2 runtime fingerprint format are unchanged; no development-state compatibility path was added.
- `cargo test -p lycoris-session-assets --test suite jarvis_tutorial_entry_keeps_authored_battle_music -- --ignored --nocapture`: **1 passed**, 0 failed. Final check reaches BattleLoop and observes60 more Runs: native BGM bank1 remains selected with music39; no bank0 play is issued after battle music begins. Final test time26.36s; log: `artifacts/combat-playtest-21/jarvis-bgm-test.log`.
- Final `cargo fmt --all` and `git diff --check` passed. Temporary model instrumentation is fully removed; `model_resources.rs` has no diff.
- `cargo build --release -p lycoris-app --bin lycoris-game`: **passed**, optimized profile,3m59s. Existing warnings remain. `lycoris-game.exe --help` passed without launching a battle. Log: `artifacts/combat-playtest-21/release-build.log`.
- Build: `target/release/lycoris-game.exe`,38,982,144 bytes,2026-10-05T14:14:51.8582219Z. SHA256 `62b1505f4c8672c1fc2e87bd16ef84b062e989109a67637be430e44345b36ee1`. Matching local archive: `artifacts/test-bin/lycoris-game-21-tutorial.exe`. `Start Playtest Vulkan.cmd` runs this rebuilt release executable.
- Full tutorial/manual acceptance remains with the user. Snapshot20's prior checks do not establish those outcomes.

## Next steps

1. Verify the source checkpoint is on `combat-system` and backed up at `origin/combat-system` (`LycorisTales/Lycoris-Tales`); finish the commit/push if an interruption preceded that action. Preserve untracked user playtests and symbols.
2. User acceptance: complete each tutorial from the reported story/debug routes, check Jarvis's music across the lesson, and inspect Volty Blast knockback. Automated coverage is component/entry coverage, not a full-battle playthrough.

### Controller repairs and debug-script lifetime investigation

- Fresh ActionStandard activation now reads animation capability from the active, already-loaded Loader201. It no longer starts at type0 when the tutorial switches ActionBase back to ActionStandard. Native IsCanInterrupt3918D0 reads Loader.GetAnimType live; the source-backed repair preserves that capability during recreation.
- Battle actor creation retains authored order+0A in the existing character field used by D0. Fresh ComThink activation honors it. Native selector -2 creates no engine; only missing file0 falls back to file1. Missing explicit nonzero files remain without an engine. The component test proves file2 is selected even with ordinary files0/1 available.
- Important new evidence: debug map994/script195 has no end instruction between the Ganz and Jarvis branches, or between Jarvis and Gerald. The accepted battle transition must retire/park the source script before it can fall into the next tutorial's setup. The reported byte730 is in that next Jarvis setup. Investigate native map/script lifetime before adding battle party-effect dispatch; no party/effect guard has been weakened.
- USA Command_0a2CD4C0 only requests ChangeGameMode and returns0. ChangeGameMode2C2E50 sets the pending scene mode and flags; it does not directly stop scripts. Need trace the subsequent native scene/map teardown and compare the port's map-mode retirement.
- Latest user confirmation: Gerald was launched from the debug room; console permits movement at the Link equip handoff, whereas this port permits neither movement nor Camp. This is covered by the focused controller regression but still needs user's full tutorial acceptance after rebuilding.

### Map detach and Volty launch repairs

- Confirmed the native lifetime boundary: USA CBackGround::DetachData2753F4 gates on attached bit40; primary slot0 at275410 reaches StopScript(-1,3) at275500..275510. DeleteData275198 invokes this detach. Saved the disassembly as `map-detach.txt`; `scene-battle.txt` shows the battle transition reaching it at2C3EC0 before releasing the script halt.
- Added the missing mode3 retirement to the battle lifecycle's DeleteBackgroundData effect, including queued map starts. Secondary/unattached data do not retire scripts. This fixes the concrete debug-launcher fallthrough mechanism without changing party effects. It also prevents old map scripts from publishing audio during battle. Jarvis's music complaint still needs an independent check; do not claim this alone proves its BGM outcome.
- Added a lifecycle regression with two map scripts and an independent action script. The initial two test runs failed because the fixture used opcode0 (End) where a yielding NOP0F was intended. An earlier commentary suspected event-file cleanup; inspection disproved that suspicion. Corrected the byte and added pre-detach liveness assertions. The next full engine run is pending.
- Added formation getter regression: a linked member reads its same-team leader's Link2; unlinked/wrong-team subjects and Base action leaders return0; writes remain no-ops.
- **Confirmed Volty knockback calculation bug:** USA polar SetInertiaMove2B2CC0 rotates by negative pitch, giving negative/upward Y for authored negative pitch. The port negated Y again. It also used the vector overload, losing the polar parameters, division by native +7C weight, and the zero-weight bit10 gate.
- Added `FallController::set_polar_inertia` following USA2B2CC0..2B2E64, including native fast sine/cosine, retained pitch/yaw/magnitude, weight scaling of all four lanes, bounce/armed bits and the zero-weight early return. Battle hit and scripted damage-motion callers now use it through their shared helper.
- Kept native damage-animation ownership of FallStart. USA39CB38..39CB9C intentionally starts fallback KnockBack only if SetDamage fails, so changing the existing event-order test would hide the real error. New regression arms a hit, starts the fall, and checks upward/away displacement over four ticks; a second checks the zero-weight gate.
- Running `cargo test -p lycoris-engine --lib` for the shared changes; output in `artifacts/combat-playtest-21/engine-tests.log`.

### Full engine pass and bounded Jarvis BGM diagnostic

- Final formation audit also matched neutral-team behavior: USA SameTeam(-2)3B6CA0..6CB8 resolves a teamF subject only to itself. Included that regression in the passing2,256-test engine run.
- Added an original-source check in `lycoris-session-assets/tests/bgm_map_lifecycle.rs`. It uses Jarvis506/14's actual configure/order/entry tail, with field490 and the initialized saved party; long dialogue is omitted. A short yielding prologue models the field startup time that the omitted dialogue normally provides.
- Initial fixture entered combat too early during field startup and was correctly refused. With32 yielding NOPs, native scene entry requests BGM bank1/music39 (Teach Me Please) at tick36; no later field-music request has appeared in the240-Run window.
- The check currently ends at LoadPartyWait before the map is attached: Jack/Jarvis/equipment models remain requested despite source reads completing. Investigating the first pending model-development record. Do not interpret this as a successful music or full tutorial acceptance check.
- Capture acknowledgments are provided by the headless fixture. No game controller actions/full battle have been automated. Temporary diagnostic-format compilation mistakes (non-Debug slots, moving a borrowed array and a private field) were corrected; these were confined to the new test.
- Original map490/script0 branches around field BGM when battle flag220 is set; tutorial8006 contains no BGM commands. Native SceneBattle2C3C90..3CD4 chooses the configured track. Quiet battle arg6 skips field-BGM pause on console; preserve that behavior rather than add an invented pause.
- Model-wait diagnosis resolved: temporary tracing showed steady incremental development through the original UI queue, finishing model4238 at the end of the240-Run window. The queued character models had simply not been reached. The initial bound was too short, not evidence of an engine loading deadlock. Removed the temporary `model_resources.rs` trace completely and extended this entry-only check to640 Runs. No production loading behavior was changed.
- The longer run then exposed another fixture error: it started in battle arena490 rather than the story's field508. Corrected the seed and prewarm dependencies to source field508/stand1 → battle490. The original506/14 prologue explicitly selects508. The rejected same-map fixture (`battle stand position has no live map`) does not prove or disprove the reported story/debug entry paths; it remains recorded rather than hidden.
- The corrected640-Run entry check passed. Tightened it to finish after60 Runs of BattleLoop, within the same640-Run ceiling, and explicitly verify the active bank and staged music in addition to requests. That final check also passed. No separate speculative music override was added: the concrete stale-map-script producer was fixed, and the opening now retains the correct track in this source-data check. The user's later-lesson audio acceptance remains open.
- Final source review reconfirmed Action301 is actually deleted on deactivation (unlike retained ComThink/Param objects), so Gerald's Base→Standard handoff exercises the fresh loaded-loader binding in the regression. No controller permission masks or Camp restrictions were bypassed.
- Updated the local research implementation-progress page to snapshot21 and the current branch name. That page is under the repository's ignored `/docs/` tree; this root-level log is the tracked interruption/validation record. Generated binaries, original assets, playtests and extracted disassembly remain outside the source commit.

## Follow-up: bed-exit sliding before the Link tutorial

- User reports Jack sliding away after getting out of bed, possibly at talk packet0, and explicitly requests a generic underlying fix. Working solo; no full-battle automated playtest.
- Source checkpoint before investigation: `97380e8` on `combat-system`, already pushed. User playtest folders and symbol dumps are untracked and must be preserved.
- The suggested506/14 is the Jarvis training-facility event. A likely match is513/8: infirmary517, Jack get-up animations from package0x11414, and later the Gerald Link lesson. Requested event-number clarification while investigating independently.
- Original513/8 starts a one-point path to[227,0,-24], radius32, motion request0, speed7 immediately before group5/animation8 (blend20), then starts talk packet0 concurrently. The earlier animation waits precede this path. Dialogue is not the movement producer.
- Reproduced the slide in a bounded original-source diagnostic: packet0 starts at tick1110; Jack moves from[139,0,-104] to[776,0,-104] by tick1200, retaining yawpi/2 and movement state1 despite passing the destination. Full battles were not run. Log: `artifacts/combat-playtest-22/bed-trace.log`.
- The first diagnostic compile used a nonexistent Actor.variant field; corrected to ActorStore.find(1,0). Strict scene diagnostics stopped on an existing unrelated map-script loading bit0x400. The movement reproduction uses the app's explicit Preview policy; it is not full native scene acceptance. No production readiness guard was changed.
- **Confirmed generic cause:** PointMove's tail calls CalcRotate after publishing the step. USA299BC8 calls SetCharaDifferFromWorldPos28B2B0; USA299C10 then calls CalcRotate2992D0. CalcRotate reads the new character+10 delta at2994E0..299510 and stores its magnitude to move+38 at2995F4. Rust reused the pre-movement TickInput.root_delta (zero for the in-place animation). Authored speed7 therefore repeatedly exceeds the4-unit speed-gain threshold, resets the facing interpolator each Run, and leaves Jack heading sideways forever.
- Repair scope: supply the published path displacement to the tail re-aim calculation, preserving ordinary MoveStart and point-change inputs. Add generic varying-speed/sync coverage and an original513/8 endpoint regression. No event-specific production branch or movement clamp.
- Added `authored_point_speed_turns_and_arrives_with_stationary_animation`: speeds2/7/12, sync0.5/1/2, zero animation displacement and motion0. Before the fix it fails at speed7/sync0.5 after drifting560 units away; `path-red.log` preserves this failure. With the fix every combination reaches its endpoint.
- The first focused check passed60 tests but exposed one older test that assumed the erroneous zero-speed turn duration (expected convergence after24 Runs). Reworked that existing test to inspect the intended ownership rule at the actual re-aim: the new curve begins at the just-committed heading, even while the drawn posture lags. It passes with the corrected speed provenance.
- `cargo test -p lycoris-engine --lib --test suite`: **2,256 unit +1,265 integration passed**,0 failed;62 ignored. Log: `artifacts/combat-playtest-22/engine-tests.log`. Replay transcript version80→81 records the changed movement behavior; no compatibility shim added.
- Original-scene regression `infirmary_get_up_path_reaches_its_authored_endpoint` reads the target from the original decoded movement record, observes arrival and checks every subsequent Run through90 Runs after packet0 for unwanted displacement. It uses full original scene bytes and no authored-path replacements. **Passed**,86.49s: packet0 begins at1110, movement becomes idle at1128 at[227.00035,0,-23.999609] (authored target[227,0,-24]); position remains unchanged through1200. Log: `artifacts/combat-playtest-22/bed-after.log`; pre-fix trace retained as `bed-before.log`.
- `cargo fmt --all -- --check` and `git diff --check` passed. Full manual scene/battle acceptance remains with the user.
- `cargo build --release -p lycoris-app --bin lycoris-game`: **passed**,4m01s, existing warnings only. `lycoris-game.exe --help` passed. Log: `artifacts/combat-playtest-22/release-build.log`.
- Build: `target/release/lycoris-game.exe`,38,981,120 bytes,2026-10-05T20:56:58.0488322Z. SHA256 `65e67bc3c211a685bdaf4c274bdf9d8acd9fdbd0d55494b09ae3b22a6f869500`. Local archive: `artifacts/test-bin/lycoris-game-22-path-steering.exe`. Existing Vulkan launcher targets the rebuilt executable.
- Source checkpoint: `Fix scripted path steering after movement publication` on `combat-system`. Git author remains LycorisTales; origin is `https://github.com/LycorisTales/Lycoris-Tales.git`. Push/remote verification is the final step. User playtest folders and symbol files remain untracked and untouched.
