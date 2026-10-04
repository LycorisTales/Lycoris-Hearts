//! Actual-pad Debug R2 route from the default spawn through the halfway menu.
//!
//! This is deliberately a recorder rather than a shortcut: Jack walks from the
//! normal map994 entry, the floor event receives its authored Cross edge, and
//! every menu/talk wait is answered through `Ps2PadState`.

use super::playback::{PlayRequest, start_session};
use lycoris_engine::{
    field_control::camera_base_yaw,
    game_state::SeedSource,
    pad::{self, Ps2PadState},
    session::PlaybackSession,
};
use std::{io, path::PathBuf};

const HALFWAY_FLOOR_SCRIPT: u32 = 196;
const HALFWAY_EVENT_SCRIPT: u32 = 4;
const HALFWAY_CONTACT: [f32; 2] = [-15.577_632, 150.069_85];

fn request() -> io::Result<PlayRequest> {
    let game_path = std::env::var_os("LYCORIS_GAME_PATH")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH USA source is required"))?;
    Ok(PlayRequest {
        dialogue_mode: Default::default(),
        sound_output: 0,
        accuracy_preview: false,
        game_path,
        file: 990,
        script: 256,
        mode: 3,
        seed: 0,
        fast_seed: Some(0),
        current_character: 1,
        widescreen: true,
        world_clock_start_ticks: super::playback::DEFAULT_WORLD_CLOCK_TICKS,
        ticks: None,
        witness: None,
        fast_forward: None,
        capture_hold: None,
        window_capture_holds: Vec::new(),
        window_capture_fast_forward_lead: None,
        preload_trigger_map: false,
        starting_map: Some(990),
        session_seed: None,
        field_entry: Some(SeedSource::DebugR2),
        normal_playtime: None,
        title_save_available: None,
        title_resume_flags: None,
        debug_block: false,
        player_attached: true,
        window_auto_confirm: None,
        message_auto_advance: false,
        voice_source_2: None,
        primary_voice_source: None,
        dual_voice_wait: false,
    })
}

fn encode_native_axis(component: f32) -> u8 {
    if component.abs() < 0.5 {
        128
    } else {
        (128.0 + component.signum() * (32.0 + component.abs()))
            .round()
            .clamp(0.0, 255.0) as u8
    }
}

fn run(
    session: &mut PlaybackSession,
    held: u16,
    sticks: [u8; 4],
    controller: &mut Ps2PadState,
) -> io::Result<()> {
    controller.sample(true, held, sticks, [0; 12]);
    session.set_pad_state(*controller);
    session.run()?;
    if let Some(frame) = session
        .world()
        .dissolve_frame
        .filter(|frame| frame.capture_pending)
    {
        session.set_dissolve_capture_ready(frame.id);
    }
    Ok(())
}

fn authored_input(session: &PlaybackSession, tick: usize, initial_row: u8) -> u16 {
    if tick % 8 != 0 {
        return 0;
    }
    let windows = session.world().messages.windows.publish();
    if let Some(window) = windows.message_box.filter(|window| window.stage == 3) {
        return if window.cursor < initial_row {
            pad::DOWN
        } else if window.cursor > initial_row {
            pad::UP
        } else {
            pad::CROSS
        };
    }
    // This covers the other authored managers (including windows 10 and 20),
    // whose native GetState waits are advanced by the same physical confirm.
    if windows.accepting_input
        || session.world().talk.runtime.balloon_accepting_input()
        || session.world().talk.runtime.waits_forever()
    {
        return pad::CROSS;
    }
    0
}

fn record_halfway_route(nonhuman: bool) -> io::Result<()> {
    let branch = if nonhuman { 750 } else { 650 };
    let selected_row = u8::from(nonhuman);
    let expected_map = if nonhuman { 313 } else { 144 };
    let (mut session, _) = start_session(&request()?, || false)?;
    let mut controller = Ps2PadState::default();
    let mut prior_sample = (0u16, [128; 4]);
    let mut replay = Vec::<(usize, u16, [u8; 4])>::new();
    let mut reached_contact = false;
    let mut action_down = false;
    let mut action_presses = 0usize;
    let mut saw_menu_event = false;
    let mut entered_branch = false;
    let mut saw_548 = false;
    let mut camera_changes_548 = 0usize;
    let mut prior_camera_548 = None;
    let mut capture_ticks_548 = Vec::<u64>::new();
    let mut phase = None;

    for tick in 0usize..24_000 {
        let world = session.world();
        let position = world
            .actors
            .find_any_variant(1)
            .and_then(|id| world.actors.get(id))
            .map(|hero| hero.placement.position);
        let mut held = 0u16;
        let mut sticks = [128; 4];

        if !saw_menu_event && world.map.displayed == Some(994) && tick >= 90 {
            if !reached_contact {
                let position = position.ok_or_else(|| {
                    io::Error::other(format!("Debug R2 hero missing at route tick {tick}"))
                })?;
                let dx = HALFWAY_CONTACT[0] - position.x;
                let dz = HALFWAY_CONTACT[1] - position.z;
                let distance = dx.hypot(dz);
                if distance <= 2.5 {
                    reached_contact = true;
                    eprintln!(
                        "R3_BRANCH{branch}_REACHED tick={tick} position={position:?} error={distance:.3}"
                    );
                } else {
                    let camera = world.camera;
                    let look_x = camera.target.x - camera.position.x;
                    let look_z = camera.target.z - camera.position.z;
                    if look_x.hypot(look_z) <= f32::EPSILON {
                        return Err(io::Error::other(format!(
                            "Debug R2 published no camera basis at route tick {tick}"
                        )));
                    }
                    let base = camera_base_yaw(look_x, look_z);
                    let angle = dx.atan2(dz) - base + std::f32::consts::FRAC_PI_2;
                    let radius = if distance > 60.0 { 90.0 } else { 24.0 };
                    sticks[0] = encode_native_axis(radius * angle.cos());
                    sticks[1] = encode_native_axis(radius * angle.sin());
                }
            } else {
                let waiting_for_action = session.interpreter().slots().iter().any(|slot| {
                    slot.live()
                        && slot.mode() == 3
                        && slot.script_number == HALFWAY_FLOOR_SCRIPT
                        && slot.cursor.0 == Some(12)
                });
                action_down = waiting_for_action && !action_down;
                if action_down {
                    held = pad::CROSS;
                    action_presses += 1;
                }
            }
        } else if saw_menu_event {
            // Only the first halfway chooser uses the requested branch row.
            // All later authored choices use their default row, as in retail.
            held = authored_input(
                &session,
                tick,
                if entered_branch { 0 } else { selected_row },
            );
        }

        if reached_contact && !action_down {
            held = authored_input(
                &session,
                tick,
                if entered_branch { 0 } else { selected_row },
            );
        }
        if (held, sticks) != prior_sample {
            eprintln!(
                "R3_BRANCH{branch}_PAD tick={tick} sample={tick}:0x{held:04x}:{}:{} position={position:?}",
                sticks[0], sticks[1]
            );
            replay.push((tick, held, sticks));
            prior_sample = (held, sticks);
        }
        run(&mut session, held, sticks, &mut controller)?;

        let world = session.world();
        saw_menu_event |= world.event_file == Some(516)
            && session.interpreter().slots().iter().any(|slot| {
                slot.live() && slot.mode() == 1 && slot.script_number == HALFWAY_EVENT_SCRIPT
            });
        entered_branch |= world.event_file == Some(branch);
        saw_548 |= world.map.displayed == Some(548);

        let flags = (
            session.interpreter().flags.get(0),
            session.interpreter().flags.get(99),
            session.interpreter().flags.get(8000),
        );
        let next_phase = (
            world.event_file,
            world.map.displayed,
            flags,
            world.field_transition.is_some(),
            world.map.transition,
        );
        if phase != Some(next_phase) {
            eprintln!(
                "R3_BRANCH{branch}_PHASE tick={} state={next_phase:?} camera={:?}",
                session.tick().0,
                world
                    .camera_system
                    .frame
                    .map(|frame| (frame.eye, frame.target))
            );
            phase = Some(next_phase);
        }

        if world.map.displayed == Some(548)
            && let Some(frame) = world.camera_system.frame
        {
            let pose = (frame.eye.map(f32::to_bits), frame.target.map(f32::to_bits));
            if prior_camera_548.is_some_and(|previous| previous != pose) {
                camera_changes_548 += 1;
                let separated = capture_ticks_548
                    .last()
                    .is_none_or(|previous| session.tick().0.saturating_sub(*previous) >= 24);
                if capture_ticks_548.len() < 4 && separated {
                    capture_ticks_548.push(session.tick().0);
                    eprintln!(
                        "R3_BRANCH{branch}_CAMERA_CAPTURE tick={} changes={camera_changes_548} eye={:?} target={:?}",
                        session.tick().0,
                        frame.eye,
                        frame.target
                    );
                }
            }
            prior_camera_548 = Some(pose);
        }

        let branch_script_live = session
            .interpreter()
            .slots()
            .iter()
            .any(|slot| slot.live() && slot.mode() == 1 && slot.script_number == 1);
        let finished = entered_branch
            && saw_548
            && !branch_script_live
            && !flags.0
            && world.field_transition.is_none()
            && world.map.transition.is_none()
            && world.map.displayed == Some(expected_map);
        if finished {
            let hero = world
                .actors
                .find_any_variant(1)
                .and_then(|id| world.actors.get(id))
                .ok_or_else(|| io::Error::other("field control returned without Jack"))?;
            assert!(
                hero.render.drawn(hero.data_attached),
                "returned hero is invisible: {:?}",
                hero.render
            );
            assert!(
                !flags.2,
                "debug-preview flag leaked into the returned field"
            );
            assert!(
                camera_changes_548 > 1,
                "548 cinematic camera did not move: {camera_changes_548} changes"
            );
            assert!(
                !capture_ticks_548.is_empty(),
                "548 produced no moving-camera capture tick"
            );

            let field_pad = replay
                .iter()
                .map(|(at, mask, axes)| format!("{at}:0x{mask:04x}:{}:{}", axes[0], axes[1]))
                .collect::<Vec<_>>()
                .join(",");
            let camera_captures = capture_ticks_548
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(",");
            eprintln!("R3_BRANCH{branch}_REPLAY --field-pad {field_pad}");
            eprintln!(
                "R3_BRANCH{branch}_CAPTURES cinematic548={camera_captures} final313={}",
                session.tick().0
            );
            eprintln!(
                "R3_BRANCH{branch}_END tick={} map={:?} hero={:?} action_presses={action_presses} camera_changes_548={camera_changes_548}",
                session.tick().0,
                world.map.displayed,
                hero.placement.position
            );
            return Ok(());
        }
    }

    let slots = session
        .interpreter()
        .slots()
        .iter()
        .filter(|slot| slot.live())
        .map(|slot| (slot.mode(), slot.script_number, slot.cursor.0))
        .collect::<Vec<_>>();
    Err(io::Error::other(format!(
        "branch{branch} route did not restore field control; reached={reached_contact} actions={action_presses} saw516={saw_menu_event} entered={entered_branch} saw548={saw_548} map={:?} slots={slots:?}",
        session.world().map.displayed
    )))
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source; records the actual Debug R2 halfway route"]
fn real_native_default_spawn_nonhuman_route_to_map313() -> io::Result<()> {
    record_halfway_route(true)
}

#[test]
#[ignore = "requires USA assets"]
fn animation_companion_750_visibility() -> io::Result<()> {
    let mut request = request()?;
    request.file = 750;
    request.script = 5;
    request.mode = 1;
    request.preload_trigger_map = true;
    request.starting_map = None;
    request.field_entry = None;
    request.widescreen = false;
    request.seed = 1;
    let (mut session, _) = start_session(&request, || false)?;
    for tick in 1..=1330 {
        session.run()?;
        if ![890, 1270, 1320].contains(&tick) {
            continue;
        }
        let snapshot = session.history().peek(session.tick()).unwrap();
        if tick == 1270 {
            for actor in &snapshot.actors {
                eprintln!(
                    "SHOT actor={} visible={} pos={:?}",
                    actor.character, actor.visible, actor.placement
                );
            }
        }
        for actor in snapshot
            .actors
            .iter()
            .filter(|a| [180, 181].contains(&a.character))
        {
            eprintln!(
                "ELF tick={tick} char={} visible={} placement={:?}",
                actor.character, actor.visible, actor.placement
            );
            let a = session.world().actors.get(actor.id).unwrap();
            assert_eq!(a.floor.attribute & 2, 0, "flight entry EVD must release Y");
            assert!(
                a.animation
                    .clips_played
                    .iter()
                    .any(|clip| clip.index == 11 && clip.set == 1025)
            );
            assert!(
                actor.placement.position.y > -200.0,
                "elf remained below scene"
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires USA assets"]
fn event_preview_751_equipment_and_signal() -> io::Result<()> {
    let mut request = request()?;
    request.file = 751;
    request.script = 1;
    request.mode = 1;
    request.preload_trigger_map = true;
    request.starting_map = None;
    request.field_entry = None;
    request.window_auto_confirm = Some(1);
    request.message_auto_advance = true;
    let (mut session, _) = start_session(&request, || false)?;
    for tick in 1..=16000 {
        session.run()?;
        if tick == 8000 {
            let axe = session.world().actors.iter().find(|a| a.number == 3044);
            assert!(axe.is_some(), "authored equipped axe must be instantiated");
            assert!(
                axe.unwrap().attachment.is_some(),
                "axe must attach to the owner bone"
            );
            let axe = axe.unwrap();
            eprintln!(
                "AXE attached={} render={:?} placement={:?} binding={:?}",
                axe.data_attached, axe.render, axe.placement, axe.attachment
            );
            eprintln!(
                "AXE snapshot {:?}",
                session
                    .history()
                    .peek(session.tick())
                    .unwrap()
                    .actors
                    .iter()
                    .find(|a| a.character == 3044)
            );
            assert!(
                axe.render.drawn(axe.data_attached),
                "axe must be visible, not merely allocated"
            );
        }
    }
    eprintln!(
        "FINAL SLOTS {:?}",
        session
            .interpreter()
            .slots()
            .iter()
            .filter(|s| s.cursor.0.is_some())
            .map(|s| (s.script_number, s.cursor.0))
            .collect::<Vec<_>>()
    );
    assert!(
        !session
            .interpreter()
            .slots()
            .iter()
            .any(|slot| slot.script_number == 2 && slot.cursor.0 == Some(7696)),
        "named animation signal must release the weapon transition loop"
    );
    Ok(())
}

#[test]
#[ignore = "requires USA assets"]
fn match_flame_follows_head_pose_752() -> io::Result<()> {
    let mut request = request()?;
    request.file = 752;
    request.script = 2;
    request.mode = 1;
    request.debug_block = true;
    request.preload_trigger_map = true;
    request.starting_map = None;
    request.field_entry = None;
    request.window_auto_confirm = Some(1);
    request.message_auto_advance = true;
    let (mut session, _) = start_session(&request, || false)?;
    let mut corrected_frames = 0;
    for tick in 1..=4800 {
        session.run()?;
        if tick >= 3600 && tick % 300 == 0 {
            for owner in &session.world().actor_particle_owners {
                let Some(pack) = &owner.pack else { continue };
                let actor = session.world().actors.get(owner.actor).unwrap();
                let mut skeleton = owner.skeleton.as_ref().unwrap().clone();
                for (node, q) in &actor.overrides.rotation {
                    skeleton.set_rotation(*node as usize, *q);
                }
                for (slot, p) in pack.tree.iter().enumerate() {
                    let actual = session.world().particles.emitters[owner.emitters[slot]]
                        .frame
                        .emitter;
                    let expected = lycoris_engine::particles::math::transpose(
                        &skeleton.render_world(p.node_index),
                    );
                    if !actor.overrides.rotation.is_empty() {
                        corrected_frames += 1;
                        for lane in 0..3 {
                            assert!(
                                (actual[3][lane] - expected[3][lane]).abs() < 0.0001,
                                "emitter ignores the native post-animation bone write: {actual:?} vs {expected:?}"
                            );
                        }
                    }
                    eprintln!(
                        "POSE tick={tick} actor={} actual={:?} corrected={:?}",
                        actor.number, actual[3], expected[3]
                    );
                }
            }
        }
    }
    assert!(
        corrected_frames > 0,
        "scene must exercise a head-looked emitter"
    );
    Ok(())
}

#[test]
#[ignore = "requires USA assets"]
fn background_attachment_lucian_660() -> io::Result<()> {
    let mut request = request()?;
    request.file = 660;
    request.script = 4;
    request.mode = 1;
    request.preload_trigger_map = true;
    request.starting_map = None;
    request.field_entry = None;
    request.window_auto_confirm = Some(1);
    request.message_auto_advance = true;
    let (mut session, _) = start_session(&request, || false)?;
    let mut sampled = 0;
    for tick in 1..=2400 {
        if tick == 100 {
            session.set_movie_input(lycoris_engine::movie::MovieInput::new(
                lycoris_engine::movie::PAD_START,
            ));
        }
        session.run()?;
        if tick >= 900 && tick % 300 == 0 {
            if let Some(actor) = session.world().actors.iter().find(|a| a.number == 162) {
                eprintln!(
                    "LUCIAN tick={tick} placement={:?} attachment={:?}",
                    actor.placement, actor.attachment
                );
                if let Some(lycoris_engine::placement::Attachment::BackgroundRoot {
                    name,
                    transform,
                }) = actor.attachment
                {
                    assert_eq!(&name[..9], b"Gground02");
                    assert!(transform.resolved);
                    // The supplied debug PS2 state has local Y=0 and Ground02
                    // world Y=-21.2893066. The animated ground stays at that height.
                    assert!((actor.placement.position.y + 21.2893).abs() < 0.1);
                    assert!(transform.local.position.y.abs() < 0.1);
                    sampled += 1;
                }
            }
        }
    }
    assert!(
        sampled >= 3,
        "event must exercise the named ground attachment"
    );
    Ok(())
}

#[test]
#[ignore = "requires USA assets"]
fn event_660_6_recursive_effect_visibility() -> io::Result<()> {
    let mut request = request()?;
    request.file = 660;
    request.script = 6;
    request.mode = 1;
    request.debug_block = true;
    request.preload_trigger_map = true;
    request.starting_map = None;
    request.field_entry = None;
    request.window_auto_confirm = Some(1);
    request.message_auto_advance = true;
    let (mut session, _) = start_session(&request, || false)?;
    let mut ambience = 0;
    for tick in 1..=600 {
        let outcome = session.run()?;
        for record in &outcome.audio.requests {
            if let lycoris_engine::world::AudioRequestKind::SePlay {
                bank: 8,
                id: 273,
                spatial,
                positional,
                ..
            } = record.kind
            {
                let initial = spatial.expect("map ambience must resolve EVA_SE04 and its listener");
                let volume = outcome
                    .audio
                    .requests
                    .iter()
                    .filter_map(|r| match r.kind {
                        lycoris_engine::world::AudioRequestKind::SeSpatial(v)
                            if v.token == initial.token =>
                        {
                            Some(v)
                        }
                        _ => None,
                    })
                    .last()
                    .unwrap_or(initial);
                assert!(positional);
                eprintln!(
                    "SPATIAL tick={tick} volume={volume:?} camera={:?}",
                    session.world().camera_system.frame
                );
                assert!(
                    volume.left.abs() < 512 && volume.right.abs() < 512,
                    "distant emitter must be attenuated"
                );
                ambience += 1;
            }
        }
        if tick == 150 || tick == 300 {
            let actor = session
                .world()
                .actors
                .iter()
                .find(|a| a.number == 4290)
                .unwrap();
            let values = actor.auto_rate.node_visibilities();
            let expected = if tick == 150 { 0.0 } else { 1.0 };
            for node in [2, 3, 4, 6, 7] {
                assert_eq!(
                    values.iter().find(|v| v.node == node).map(|v| v.value),
                    Some(expected),
                    "DummyBox01 and its drawable descendants must share the recursive command at tick {tick}"
                );
            }
            eprintln!(
                "EFFECT tick={tick} visibility={values:?} camera={:?}",
                session.world().camera_system.frame
            );
        }
    }
    assert_eq!(ambience, 1);
    let expected = session.world().audio.spatial.clone();
    session.seek(lycoris_core::Tick(450), |_| false)?;
    for _ in 451..=600 {
        session.run()?;
    }
    assert_eq!(
        session.world().audio.spatial,
        expected,
        "seek must reproduce listener and emitter bindings"
    );
    Ok(())
}

#[test]
#[ignore = "requires USA assets"]
fn evd_image_and_paf_source_playback() -> io::Result<()> {
    for (file, script, ticks) in [(800, 1, 180), (811, 6, 120)] {
        let mut request = request()?;
        request.file = file;
        request.script = script;
        request.mode = 1;
        request.debug_block = false;
        request.preload_trigger_map = false;
        request.starting_map = None;
        request.field_entry = None;
        request.message_auto_advance = true;
        request.window_auto_confirm = Some(1);
        let (mut session, _) = start_session(&request, || false)?;
        let mut cache = lycoris_render::script_sprites::TextureCache::new();
        let mut count = 0;
        let mut expected = String::new();
        for tick in 1..=ticks {
            let outcome = session.run()?;
            expected = outcome.digest;
            for sprite in session.world().script_sprites.published() {
                if tick == 60 {
                    eprintln!("SPRITE {file}/{script}: {:?}", sprite.sprite);
                }
                if sprite.sprite.textured() {
                    let Some((item, image)) =
                        lycoris_render::script_sprites::compose(&sprite, &mut cache, true)?
                    else {
                        continue;
                    };
                    assert!(item.texture.is_some());
                    assert!(image.is_some());
                    count += 1;
                    if count == 1 {
                        eprintln!(
                            "IMAGE {file}/{script} first tick={tick} slot={} identity={:#x} size={:?}",
                            sprite.sprite.texture_slot, sprite.texture_identity, sprite.sprite.size
                        );
                    }
                }
            }
        }
        assert!(count > 0, "{file}/{script} must publish textured sprites");
        session.seek(lycoris_core::Tick(60), |_| false)?;
        for _ in 61..=ticks {
            let outcome = session.run()?;
            if outcome.tick.0 == ticks {
                assert_eq!(outcome.digest, expected);
            }
        }
        eprintln!("IMAGE {file}/{script}: {count} textured publications, seek restored");
    }
    Ok(())
}

#[test]
#[ignore = "requires USA assets"]
fn orbit_camera_655_2_source_pan_and_seek() -> io::Result<()> {
    use lycoris_engine::camera_runtime::CameraMode;
    let mut request = request()?;
    request.file = 655;
    request.script = 2;
    request.mode = 1;
    request.debug_block = false;
    request.preload_trigger_map = false;
    request.starting_map = None;
    request.field_entry = None;
    request.message_auto_advance = true;
    request.window_auto_confirm = Some(1);
    let (mut session, _) = start_session(&request, || false)?;
    let mut first = None;
    let mut previous = None;
    let mut matched = false;
    let mut expected = None;
    let mut stop_tick = 0;
    for tick in 1..=4000 {
        session.run()?;
        let system = &session.world().camera_system.system;
        if system.mode() == CameraMode::Rlh {
            let orbit = &system.orbit;
            let frame = session.world().camera_system.frame.unwrap();
            if first.is_none() {
                first = Some(tick);
                eprintln!("ORBIT first={tick} state={orbit:?} frame={frame:?}");
            }
            assert_eq!(orbit.velocity.to_bits(), 0x3c0efa35);
            assert_eq!(orbit.radius.to_bits(), 0x438fc0d6);
            assert_eq!(frame.eye[1], -80.0);
            if let Some(eye) = previous {
                assert_ne!(frame.eye, eye);
            }
            previous = Some(frame.eye);
            if (orbit.yaw - f32::from_bits(0x402bc2a2)).abs() < 0.00001 {
                for (actual, expected) in frame.eye.into_iter().zip([145.08125, -80.0, -671.89624])
                {
                    assert!((actual - expected).abs() < 0.002, "{actual} != {expected}");
                }
                eprintln!("ORBIT console mid-pan match tick={tick} frame={frame:?}");
                matched = true;
            }
            if tick == first.unwrap() + 160 {
                expected = Some(system.clone());
                stop_tick = tick;
                break;
            }
        }
    }
    assert!(matched, "must reproduce supplied console mid-pan state");
    session.seek(lycoris_core::Tick(first.unwrap() + 30), |_| false)?;
    while session.world().tick() < stop_tick {
        session.run()?;
    }
    assert_eq!(
        Some(&session.world().camera_system.system),
        expected.as_ref(),
        "checkpoint must restore orbit momentum and angle"
    );
    Ok(())
}

#[test]
#[ignore = "requires USA assets"]
fn event_505_2_attached_paper_fade_and_flyer() -> io::Result<()> {
    let mut request = request()?;
    request.file = 505;
    request.script = 2;
    request.mode = 1;
    request.debug_block = false;
    request.preload_trigger_map = true;
    request.starting_map = None;
    request.field_entry = None;
    request.message_auto_advance = true;
    request.window_auto_confirm = Some(1);
    let (mut session, _) = start_session(&request, || false)?;
    let mut previous = None;
    let mut cache = lycoris_render::script_sprites::TextureCache::new();
    for tick in 1..=22000 {
        session.run()?;
        let world = session.world();
        let packet = world.talk.packet_index;
        if previous != Some(packet) {
            eprintln!(
                "PAPER tick={tick} packet={packet} camera={:?}",
                world.camera_system.frame.map(|f| (f.eye, f.target))
            );
            for actor in world
                .actors
                .iter()
                .filter(|a| matches!(a.number, 1 | 2 | 2205 | 2222))
            {
                eprintln!(
                    "ACTOR tick={tick} num={} render={:?} pos={:?} attachment={:?}",
                    actor.number, actor.render, actor.placement, actor.attachment
                );
            }
            for sprite in world.script_sprites.published() {
                let result = lycoris_render::script_sprites::compose(&sprite, &mut cache, true);
                eprintln!(
                    "SPRITE tick={tick} value={:?} texture={} compose={:?}",
                    sprite.sprite,
                    sprite.texture_identity,
                    result.as_ref().map(|v| v.is_some())
                );
            }
            previous = Some(packet);
        }
        if tick == 4250 || tick == 8210 {
            let number = if tick == 4250 { 2205 } else { 2222 };
            let prop = world.actors.iter().find(|a| a.number == number).unwrap();
            assert_eq!(
                prop.auto_rate.transparency(2),
                0.0,
                "attached paper at tick {tick}"
            );
        }
        if packet == 34 {
            let sprites = world.script_sprites.published();
            assert_eq!(sprites.len(), 3);
            for sprite in sprites {
                assert_eq!(sprite.sprite.corners, [0x8080_8080; 4]);
                assert!(
                    lycoris_render::script_sprites::compose(&sprite, &mut cache, true)?.is_some()
                );
            }
            break;
        }
    }
    Ok(())
}
