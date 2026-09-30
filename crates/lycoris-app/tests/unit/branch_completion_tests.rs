//! Focused actual-source continuation probes for the Debug Room halfway menu.
use lycoris_engine::{
    pad::{self, Ps2PadState},
    session::PlaybackSession,
};
use std::io;

fn menu_input(session: &PlaybackSession, tick: usize, row: u8) -> Option<u16> {
    if tick % 8 != 0 {
        return None;
    }
    let windows = session.world().messages.windows.publish();
    if let Some(window) = windows.message_box.filter(|w| w.stage == 3) {
        return Some(if window.cursor < row {
            pad::DOWN
        } else if window.cursor > row {
            pad::UP
        } else {
            pad::CROSS
        });
    }
    if windows.accepting_input {
        return Some(pad::CROSS);
    }
    if session.world().talk.runtime.balloon_accepting_input()
        || session.world().talk.runtime.waits_forever()
    {
        return Some(pad::CROSS);
    }
    None
}

fn run(
    session: &mut PlaybackSession,
    held: u16,
    sticks: [u8; 4],
    pad: &mut Ps2PadState,
) -> io::Result<()> {
    pad.sample(true, held, sticks, [0; 12]);
    session.set_pad_state(*pad);
    let outcome = session.run()?;
    for event in outcome.events {
        if matches!(
            event,
            lycoris_engine::world::SessionEvent::MapTransitionStarted { .. }
        ) {
            eprintln!(
                "BRANCH_MAP_EVENT {event:?} seed_flags={:?}",
                session
                    .world()
                    .session_seed
                    .as_ref()
                    .map(|s| (s.state.flags.get(0), s.state.flags.get(99)))
            );
        }
    }
    if let Some(frame) = session
        .world()
        .dissolve_frame
        .filter(|frame| frame.capture_pending)
    {
        session.set_dissolve_capture_ready(frame.id);
    }
    Ok(())
}

fn halfway(branch: u32, row: u8, expected_map: u32) -> io::Result<()> {
    super::healing_playback_tests::native_debug_floor_with_input(
        196,
        4,
        |session, tick| menu_input(session, tick, row),
        |session| continue_halfway(session, branch, expected_map),
    )
}

fn continue_halfway(
    session: &mut PlaybackSession,
    branch: u32,
    expected_map: u32,
) -> io::Result<()> {
    let mut pad = Ps2PadState::default();
    let mut entered = false;
    let mut first_camera = None;
    let mut camera_changed = false;
    let mut prior_camera = None;
    let mut camera_changes = 0usize;
    let mut maps = Vec::new();
    let mut previous = None;
    for tick in 0..16_000usize {
        let held = menu_input(session, tick, 0).unwrap_or(0);
        run(session, held, [128; 4], &mut pad)?;
        let world = session.world();
        entered |= world.event_file == Some(branch as i32);
        if entered {
            if maps.last() != Some(&world.map.displayed) {
                maps.push(world.map.displayed);
            }
            if let Some(frame) = world.camera_system.frame {
                let pose = (frame.eye.map(f32::to_bits), frame.target.map(f32::to_bits));
                if prior_camera.is_some_and(|previous| previous != pose) {
                    camera_changes += 1;
                }
                prior_camera = Some(pose);
                if let Some(first) = first_camera {
                    camera_changed |= pose != first;
                } else {
                    first_camera = Some(pose);
                }
            }
        }
        let flags = (
            session.interpreter().flags.get(0),
            session.interpreter().flags.get(99),
            session.interpreter().flags.get(8000),
        );
        let state = (
            world.event_file,
            world.map.displayed,
            flags,
            world.field_transition.is_some(),
            world.map.transition,
        );
        if previous != Some(state) {
            eprintln!(
                "BRANCH{branch} tick={} state={state:?} hero={:?}",
                session.tick().0,
                world
                    .actors
                    .find_any_variant(1)
                    .and_then(|id| world.actors.get(id))
                    .map(|hero| (
                        hero.placement.position,
                        hero.floor.landscape_follow,
                        hero.floor.attribute,
                        hero.floor.land_normal,
                        hero.floor.land_event
                    ))
            );
            previous = Some(state);
        }
        if entered && tick % 1000 == 0 {
            eprintln!(
                "BRANCH{branch}_CAMERA tick={} map={:?} changes={camera_changes} eye={:?}",
                session.tick().0,
                world.map.displayed,
                world.camera_system.frame.map(|f| f.eye)
            );
        }
        for event in world.events() {
            if matches!(
                event,
                lycoris_engine::world::SessionEvent::MapTransitionStarted { .. }
            ) {
                eprintln!("BRANCH{branch}_MAP_EVENT {event:?}");
            }
        }
        let branch_script_live = session
            .interpreter()
            .slots()
            .iter()
            .any(|slot| slot.live() && slot.mode() == 1 && slot.script_number == 1);
        if entered
            && !branch_script_live
            && !flags.0
            && world.field_transition.is_none()
            && world.map.transition.is_none()
        {
            assert_eq!(
                world.map.displayed,
                Some(expected_map),
                "halfway event returned to wrong field map: {maps:?}"
            );
            assert!(
                !flags.2,
                "debug-preview flag leaked into later field events"
            );
            assert!(camera_changed, "event camera stayed frozen");
            let hero = world
                .actors
                .find_any_variant(1)
                .and_then(|id| world.actors.get(id))
                .ok_or_else(|| io::Error::other("returned hero absent"))?;
            assert!(
                hero.render.drawn(hero.data_attached),
                "returned hero invisible"
            );
            if branch == 650 {
                let position = hero.placement.position;
                assert!(
                    (position.x - 297.0).abs() < 1.0
                        && position.y.abs() < 1.0
                        && (position.z + 188.0).abs() < 1.0,
                    "650/1 endpoint differs from supplied console state: {position:?}"
                );
            }
            eprintln!(
                "BRANCH{branch}_END tick={} maps={maps:?} hero={:?} camera_changed={camera_changed}",
                session.tick().0,
                hero.placement.position
            );
            if branch == 650 {
                return super::human_return_tests::verify_post_650_80994(session);
            }
            return Ok(());
        }
    }
    let slots = session
        .interpreter()
        .slots()
        .iter()
        .filter(|s| s.live())
        .map(|s| (s.mode(), s.script_number, s.cursor.0))
        .collect::<Vec<_>>();
    Err(io::Error::other(format!(
        "branch{branch} failed to restore field control; entered={entered} maps={maps:?} slots={slots:?}"
    )))
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source and the actual DebugR2 halfway menu"]
fn real_native_halfway_human_returns_to_console_position() -> io::Result<()> {
    halfway(650, 0, 144)
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source and the actual DebugR2 halfway menu"]
fn real_native_halfway_nonhuman_restores_field() -> io::Result<()> {
    halfway(750, 1, 313)
}
