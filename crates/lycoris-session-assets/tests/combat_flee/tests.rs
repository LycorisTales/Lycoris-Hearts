//! Bounded successful Flee866 window using the actual USA battle and item scripts.
//! Stops at the exact white endpoint, then checks a clone of its held fade owner.
use super::{outcome_scenario, start_outcome, step};
use lycoris_core::{GameBuild, sha256::Sha256};
use lycoris_engine::{
    combat::{
        ai::nearest_landscape_point,
        movement::MovementRequest,
        runtime::BattlePhase,
        tactics_presentation::{TacticsMode, TacticsPanel, TacticsRow},
    },
    pad::{CROSS, DOWN, L1, Ps2PadState},
    session::PlaybackSession,
    world::{EventAssets, fall_ground::PreparedFallGround},
};
use lycoris_session_assets::SourceAssets;
use std::{io, path::Path};

fn original_exit_program(assets: &mut SourceAssets) -> io::Result<()> {
    let bytes = assets
        .payload(true, 1, 1)?
        .ok_or_else(|| io::Error::other("original USA battle file1/script1 absent"))?;
    assert_eq!(bytes.len(), 2140);
    assert_eq!(
        Sha256::digest_hex(&bytes),
        "33905ff2f4f4895e8c80dcb867f5056ea5a94156e7841cb67b0adf79600dbe14"
    );
    // Actual source at0x82C: Command67,30 ticks,hold,explicit white RGB.
    let authored = [0x8000_0267u32, 0x0017_001e, 0x80e0_e0e0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>();
    assert_eq!(&bytes[0x82c..0x838], authored.as_slice());
    Ok(())
}

fn flee_buttons(session: &PlaybackSession, pulse: bool) -> io::Result<u16> {
    if !pulse {
        return Ok(0);
    }
    let manager = session.world().battle.presentation.tactics.as_ref();
    if let Some(manager) = manager.filter(|manager| manager.mode == TacticsMode::Items) {
        if let Some(menu) = manager
            .menu_frames()
            .iter()
            .find(|menu| menu.panel == TacticsPanel::Items)
        {
            let row = menu
                .rows
                .iter()
                .position(|row| matches!(row, TacticsRow::Item(item) if item.number == 866))
                .ok_or_else(|| io::Error::other("native menu omitted declared Flee Ball866"))?;
            return Ok(if menu.selected_row == row {
                CROSS
            } else {
                DOWN
            });
        }
    } else if manager.is_none_or(|manager| manager.mode == TacticsMode::Normal) {
        return Ok(L1);
    }
    Ok(0)
}

#[test]
#[ignore = "requires original USA ISO through LYCORIS_GAME_PATH; bounded successful Flee window"]
fn usa_flee_ball_success_moves_to_source_edge_and_publishes_white_fade() -> io::Result<()> {
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut observer_assets, build, _) = SourceAssets::open(Path::new(&path))?;
    assert_eq!(build, GameBuild::Usa);
    original_exit_program(&mut observer_assets)?;
    // The independent observer needs its own prepared archive and scene
    // metadata for the declared arena241, just like the session provider.
    assert!(observer_assets.prepare_map_load(241)?);
    // Declared initial inventory and native regular-battle conditions only.
    // No live control, RNG, action, result, fade or actor-position mutations.
    let mut session = start_outcome(outcome_scenario([9, 0, 6]), None, true)?;
    let mut pad = Ps2PadState::default();
    let mut loop_tick = None;
    let mut started = None;
    let mut source_origin = None;
    let mut source_direction = None;
    let mut escaped_tick = None;
    let mut white_start = None;
    let mut white_publications = Vec::new();
    let mut saw_item_script = false;
    let mut saw_effect = false;
    let mut saw_success_visual = false;
    let mut camera_attachment_samples = 0u32;
    let mut saw_white_complete = false;
    let mut saw_owner_hold = false;
    // A test execution budget, not a gameplay timer. Entry is bounded too.
    for run in 0..900u32 {
        let phase = session.world().battle.runtime.as_ref().map(|r| r.phase());
        if phase == Some(BattlePhase::BattleLoop) {
            loop_tick.get_or_insert(session.tick().0);
        }
        if let Some(begin) = loop_tick {
            assert!(
                session.tick().0 - begin <= 360,
                "Flee window exceeded360ticks after BattleLoop"
            );
        }
        let buttons = if phase == Some(BattlePhase::BattleLoop) && started.is_none() {
            flee_buttons(&session, run % 12 == 0)?
        } else {
            0
        };
        let visual_before = session
            .world()
            .actors
            .iter()
            .filter(|actor| {
                actor.number == 4099 && actor.modelling_selector == Some(2) && actor.data_attached
            })
            .map(|actor| {
                (
                    actor.id,
                    actor.local_position().as_array(),
                    actor.placement.matrix(),
                    actor.movement.catch_camera(),
                )
            })
            .collect::<Vec<_>>();
        // Actors run before Camera. Once the visual exists, Capture_sub
        // reads this live background pose rather than the next draw frame.
        // Entry itself need not have a qualified camera yet.
        let camera_matrix_before = if visual_before.is_empty() {
            None
        } else {
            let camera = &session.world().camera_system.system;
            Some(lycoris_engine::camera_runtime::look_at_world(
                camera.camera_world_position()?,
                camera.target().world_position(),
                camera.lens().roll_214,
            )?)
        };
        step(&mut session, &mut pad, buttons)?;
        let tick = session.tick().0;
        let world = session.world();
        let live_scripts = session
            .interpreter()
            .slots()
            .iter()
            .filter(|slot| slot.live())
            .map(|slot| {
                (
                    slot.index,
                    slot.mode(),
                    slot.script_number,
                    slot.defaults.character,
                    slot.cursor.0,
                    slot.values.local[0],
                )
            })
            .collect::<Vec<_>>();
        saw_item_script |= live_scripts.iter().any(|row| row.1 == 2 && row.2 == 8);
        saw_effect |= world.actors.iter().any(|actor| actor.number == 4136);
        for effect in world.actors.iter().filter(|actor| {
            actor.number == 4099 && actor.modelling_selector == Some(2) && actor.data_attached
        }) {
            if !saw_success_visual {
                assert!(
                    started.is_some(),
                    "4099/model2 appeared before successful Escape"
                );
                assert_eq!(effect.file.map(|file| file.disk.0), Some(2225));
                eprintln!(
                    "flee-source success_visual tick={tick} actor={:?} model={:?} position={:?}",
                    effect.id,
                    effect.modelling_selector,
                    effect.local_position()
                );
            }
            saw_success_visual = true;
            let connection = effect.movement.connection();
            if connection.target == Some(lycoris_engine::movement::connect::CaptureTarget::Camera) {
                assert_eq!(connection.kind, 1, "source camera connection disconnected");
                assert_eq!(connection.capture_offset, [0.0, 0.0, 400.0, 0.0]);
                assert!(connection.capture_local);
                let camera_matrix_before = camera_matrix_before
                    .expect("camera attachment preceded the source visual's40tick approach");
                assert_eq!(connection.captured_matrix, camera_matrix_before);
                let desired = lycoris_engine::dynamics::transform_point(
                    &camera_matrix_before,
                    [0.0, 0.0, 400.0],
                );
                assert_eq!(connection.captured_position, desired);
                if let Some((_, previous, matrix, None)) =
                    visual_before.iter().find(|row| row.0 == effect.id)
                {
                    // Native Connect writes world-position differ, then Reflect
                    // consumes it through the current rigid handler frame. Use
                    // those exact f32 operations; no positional tolerance.
                    let delta = std::array::from_fn(|lane| desired[lane] - previous[lane]);
                    let local = lycoris_engine::dynamics::transform_direction(
                        &lycoris_engine::dynamics::inverse_rotate(matrix),
                        delta,
                    );
                    let reflected = lycoris_engine::dynamics::transform_direction(
                        &effect.placement.matrix(),
                        local,
                    );
                    let expected: [f32; 3] =
                        std::array::from_fn(|lane| previous[lane] + reflected[lane]);
                    assert_eq!(
                        effect.local_position().as_array(),
                        expected,
                        "camera-connected Flee visual stopped following its native target"
                    );
                    camera_attachment_samples += 1;
                }
                eprintln!(
                    "flee-source camera_visual tick={tick} position={:?} captured={desired:?} catch={:?}",
                    effect.local_position(),
                    effect.movement.catch_camera()
                );
            }
        }
        let jack = world
            .battle
            .characters
            .iter()
            .find(|actor| actor.order.character == 1 && !actor.effect);
        if let Some(jack) = jack {
            let plugin = &world.battle.plugins[&jack.actor];
            let actor = world.actors.get(jack.actor).unwrap();
            let position = actor.local_position().as_array();
            assert!(position.into_iter().all(f32::is_finite));
            if plugin.ids[0] == 0x103 {
                if let Some(escape) = &plugin.escape {
                    if escape.phase() == 1 && started.is_none() {
                        let mut ground = PreparedFallGround::new(world, &mut observer_assets)?;
                        let lines = ground.battle_lines()?;
                        // BattleCharacter.position is refreshed at the start of its
                        // native plugin pass, before field root-motion reflection.
                        let nearest =
                            nearest_landscape_point(&lines, jack.position)?.ok_or_else(|| {
                                io::Error::other("arena241 has no eligible escape edge")
                            })?;
                        let expected = (nearest.point[0] - jack.position[0])
                            .atan2(nearest.point[2] - jack.position[2]);
                        let Some(MovementRequest::Direction {
                            mode,
                            magnitude,
                            yaw,
                            flags,
                        }) = plugin.movement.request
                        else {
                            panic!("Escape did not start native MoveToDirection");
                        };
                        assert_eq!((mode, magnitude, flags), (-1, 1.0, 1));
                        assert_eq!(
                            yaw.to_bits(),
                            expected.to_bits(),
                            "escape direction differs from the source nearest edge"
                        );
                        assert_ne!(jack.action.status_invincibility & 2, 0);
                        started = Some(tick);
                        source_origin = Some(jack.position);
                        source_direction = Some([yaw.sin(), yaw.cos()]);
                        eprintln!(
                            "flee-source start={tick} origin={:?} nearest={nearest:?} edge={:?} yaw={yaw:?}",
                            jack.position, lines[nearest.line_index]
                        );
                    }
                    if escape.escaped() && escaped_tick.is_none() {
                        escaped_tick = Some(tick);
                        let start = started.expect("escaped without first Escape process");
                        assert_eq!(tick - start, 60, "native Escape latch is60sync ticks");
                        let origin = source_origin.unwrap();
                        let direction = source_direction.unwrap();
                        let outward = (position[0] - origin[0]) * direction[0]
                            + (position[2] - origin[2]) * direction[1];
                        assert!(
                            outward > 0.0,
                            "Escape root motion did not advance toward source edge: {origin:?}->{position:?}"
                        );
                        eprintln!("flee-source escaped={tick} displacement_toward_edge={outward}");
                    }
                }
            }
            if loop_tick.is_some() && (started.is_some() || saw_effect || run % 12 == 0) {
                eprintln!(
                    "flee-source tick={tick} phase={:?} result={:04x} control={:x} escape={:?} battlepos={:?} fieldpos={position:?} yaw={} move={:?} action={} motion={} rootdelta={:?} floor_velocity={:?} invincible={} fade={:?} scripts={live_scripts:?}",
                    world.battle.runtime.as_ref().map(|r| r.phase()),
                    world.battle.result_word,
                    plugin.ids[0],
                    plugin.escape,
                    jack.position,
                    actor.local_posture().yaw,
                    plugin.movement.request,
                    jack.action.public_status(),
                    plugin.native_motion_kind,
                    actor.animation.root_delta,
                    actor.floor.previous_velocity,
                    jack.action.status_invincibility,
                    world.fade_colors
                );
            }
        }
        if world
            .fade
            .get(0)
            .is_some_and(|fade| fade.target_color() == 0x80e0_e0e0)
        {
            assert_eq!(world.battle.result_word, 0x8306);
            assert!(world.battle.escaped);
            assert!(escaped_tick.is_some());
            let elapsed = tick - *white_start.get_or_insert(tick);
            assert_eq!(elapsed as usize, white_publications.len());
            let colors = world.fade_colors[0].expect("active white fade omitted its publication");
            assert_eq!(colors, [colors[0]; 4], "white fade is uniform, curve0");
            let [red, green, blue, alpha] = colors[0].to_le_bytes();
            assert_eq!([red, green, blue], [red; 3], "white fade changed hue");
            // USA2B0FC0..2B100C interpolates every lane with MULA/MADD,
            // then CVT.W.S truncates. Equal RGB endpoints can occupy either
            // integer bin223/224. This is not an exact intermediate hardware
            // bit oracle; no production arithmetic is changed for the test.
            assert!(matches!(red, 0xdf | 0xe0), "white RGB left its native bins");
            let authored_elapsed = elapsed.min(30);
            let expected_alpha = (128 * authored_elapsed / 30) as u8;
            assert_eq!(
                alpha, expected_alpha,
                "white fade alpha at elapsed{elapsed}"
            );
            // t=0,1/2,1 are exactly representable. RGB and alpha are exact
            // there, including the final actual source publication.
            if matches!(authored_elapsed, 0 | 15 | 30) {
                let exact = (u32::from(expected_alpha) << 24) | 0x00e0_e0e0;
                assert_eq!(colors, [exact; 4]);
            }
            white_publications.push(colors[0]);
            let expected_fade = world.fade_colors;
            let fade_working = world.fade.get(0).unwrap().working();
            let held_owner = (elapsed == 30).then(|| world.fade.get(0).unwrap().clone());
            let lease = session
                .latest()
                .ok_or_else(|| io::Error::other("fade snapshot absent"))?;
            assert_eq!(
                lease.snapshot().fade,
                expected_fade,
                "native white fade was not published to the renderer"
            );
            if elapsed == 30 {
                assert_eq!(fade_working, 3, "native hold flag");
                assert_eq!(colors, [0x80e0_e0e0; 4]);
                saw_white_complete = true;
                // The authored script requests mode1 at this endpoint; another
                // session Run enters field-return teardown. Verify native hold
                // on the exact source-produced owner without extending the
                // camera assertion past the successful battle window.
                let mut held_owner = held_owner.expect("source fade owner absent at endpoint");
                assert_eq!(held_owner.run(1.0, false)?, Some([0x80e0_e0e0; 4]));
                assert_eq!(held_owner.working(), 3, "completed fade owner lost hold");
                saw_owner_hold = true;
                eprintln!(
                    "flee-source owner_hold after_published_tick={tick} color=80e0e0e0 working=3; no additional world publication"
                );
                break;
            }
        }
    }
    assert!(
        loop_tick.is_some(),
        "fixture did not reach BattleLoop within entry budget"
    );
    assert!(
        saw_item_script && saw_effect,
        "actual Jack script8 / effect4136 never ran"
    );
    assert!(
        started.is_some() && escaped_tick.is_some(),
        "actual SE7A did not complete Escape103"
    );
    assert!(
        saw_success_visual,
        "successful Flee skipped item8's native property24&0x800 branch (4099/model2)"
    );
    assert!(
        camera_attachment_samples >= 2,
        "item8 never continuously attached its success visual to the camera after40ticks"
    );
    assert!(
        saw_white_complete,
        "authored white exit fade never reached its endpoint"
    );
    assert!(
        saw_owner_hold,
        "source-produced fade owner did not retain its endpoint"
    );
    assert_eq!(
        white_publications.len(),
        31,
        "actual elapsed0..30 must all publish"
    );
    assert!(
        white_publications
            .iter()
            .any(|color| (color >> 24) > 0 && (color >> 24) < 128),
        "white fade skipped its authored intermediate colours"
    );
    eprintln!(
        "flee-source summary loop={loop_tick:?} start={started:?} escaped={escaped_tick:?} white={white_start:?} source_publications={} owner_hold={saw_owner_hold} published={white_publications:x?}",
        white_publications.len()
    );
    Ok(())
}
