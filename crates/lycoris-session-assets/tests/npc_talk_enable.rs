//! Regression for native immediate prologues before schedule-percent entry.
use lycoris_engine::{
    message::{WindowInput, item_select_window::ItemSelectKind},
    pad::{CIRCLE, Ps2PadState},
    profile::{chara_para_code_field, read_personal_field},
};
use std::io;

fn source_talk(
    number: u16,
    map: u16,
    expected_enable: i64,
    shop: bool,
    hero_position: [f32; 3],
    hero_yaw: f32,
) -> io::Result<()> {
    let time = 8 * 3600 * 60;
    // Actual approach poses captured in the supplied shop/Thanos states.
    // NPC root minus80 placed Jack inside their authored impassable counters.
    let mut session = super::person_interaction::start_near_at_with_window_confirm_and_yaw(
        Some(hero_position),
        Some(map),
        time,
        None,
        hero_yaw,
    )?;
    for _ in 0..120 {
        session.run()?;
    }
    let hero = session
        .world()
        .actors
        .iter()
        .find(|a| a.number == 1)
        .unwrap();
    let high = u32::from(hero.floor.attribute & 4 == 0)
        | (u32::from(hero.floor.touched) << 1)
        | (((hero.floor.attribute >> 8) & 1) << 2);
    assert!(
        lycoris_engine::movement::take_height(hero.floor.land_normal, high),
        "source fixture starts in a blocked landscape: {:?}",
        hero.floor
    );
    assert!(
        hero.floor_hit,
        "source fixture has no accepted supporting floor"
    );
    eprintln!(
        "TALK_SPAWN NPC={number} position={:?} floor_payload={:#x}",
        hero.placement.position, hero.floor.land_normal
    );
    let person = session.world().persons.get(number).unwrap();
    assert_eq!(person.map, map);
    assert_eq!(
        person.list, 1,
        "unexpected native schedule list in source fixture"
    );
    assert_eq!(
        person.phase, 16,
        "authored startup did not reach ordinary activity"
    );
    let record = session
        .world()
        .session_seed
        .as_ref()
        .unwrap()
        .state
        .people
        .get(u32::from(number))
        .unwrap();
    let enable = read_personal_field(record, chara_para_code_field(17).unwrap());
    assert_eq!(
        enable, expected_enable,
        "schedule-percent entry skipped authored character-parameter17 prologue"
    );
    eprintln!(
        "TALK_ENABLE NPC={number} map={map} parameter17={enable} action_script={}",
        person.action_script
    );
    session.set_pad_state(Ps2PadState {
        connected: true,
        held: CIRCLE,
        pressed: CIRCLE,
        ..Default::default()
    });
    session.run()?;
    session.set_pad_state(Ps2PadState {
        connected: true,
        ..Default::default()
    });
    let mut saw_dialogue = false;
    let mut saw_shop = false;
    let mut recovered = false;
    for elapsed in 0..2400 {
        session.run()?;
        let world = session.world();
        let view = &world.talk.snapshot;
        saw_dialogue |= view.page.is_some() && view.total > 0;
        let shop_visible = view
            .windows
            .item_select
            .as_ref()
            .is_some_and(|w| w.shown && w.kind == ItemSelectKind::Shop);
        saw_shop |= shop_visible;
        let balloon_visible = view.balloon.live.is_some();
        let p = world.persons.get(number).unwrap();
        if saw_dialogue
            && (!shop || saw_shop)
            && p.phase == 16
            && p.flags[2] & 12 == 0
            && !session.interpreter().flags.get(0)
            && !shop_visible
            && !balloon_visible
        {
            recovered = true;
            break;
        }
        // Exercise native menu input: enter the shop's first authored choice,
        // then cancel its card and subsequent choices to finish interaction.
        if elapsed % 12 == 0 {
            if shop_visible || (balloon_visible && (!shop || saw_shop)) {
                session.push_window_input(WindowInput::Cancel);
            } else if balloon_visible {
                session.push_window_input(WindowInput::Confirm);
            }
        }
    }
    eprintln!(
        "TALK_ENABLE_END NPC={number} dialogue={saw_dialogue} shop={saw_shop} recovered={recovered} tick={} phase={} flags={:?} window={:?}",
        session.tick().0,
        session.world().persons.get(number).unwrap().phase,
        session.world().persons.get(number).unwrap().flags,
        session.world().talk.snapshot.windows.item_select
    );
    assert!(
        saw_dialogue,
        "Circle produced no authored text for NPC {number}"
    );
    assert!(
        !shop || saw_shop,
        "authored merchant choice never opened the shop"
    );
    assert!(
        recovered,
        "NPC {number} interaction did not close and restore controls"
    );
    let before = session
        .world()
        .actors
        .iter()
        .find(|a| a.number == 1)
        .unwrap()
        .placement
        .position;
    // Stick directions are relative to each authored map camera. Walk away
    // from the counter, not along a hardcoded screen direction that may press
    // Jack into it. Preserve the position-change assertion below.
    let target = session
        .world()
        .actors
        .iter()
        .find(|a| a.number == u32::from(number))
        .unwrap()
        .placement
        .position;
    let camera = &session.world().camera;
    let camera_yaw = lycoris_engine::field_control::camera_base_yaw(
        camera.target.x - camera.position.x,
        camera.target.z - camera.position.z,
    );
    let away_yaw = lycoris_engine::movement::look_at(target.as_array(), before.as_array()).1;
    let stick_angle = away_yaw - camera_yaw + std::f32::consts::FRAC_PI_2;
    // Invert the native 32-unit axis deadzone, retaining the desired polar angle.
    let raw_axis = |axis: f32| -> u8 {
        if axis.abs() < 0.5 {
            128
        } else {
            (128.0 + axis.signum() * (axis.abs() + 32.0))
                .round()
                .clamp(0.0, 255.0) as u8
        }
    };
    let sticks = [
        raw_axis(stick_angle.cos() * 90.0),
        raw_axis(stick_angle.sin() * 90.0),
        128,
        128,
    ];
    let movement_pad = Ps2PadState {
        connected: true,
        sticks,
        ..Default::default()
    };
    let [x, y] = movement_pad.native_stick_position();
    let expected = lycoris_engine::field_control::select_intent(
        camera_yaw,
        y.atan2(x),
        x.hypot(y),
        true,
        0,
        1,
        1,
    );
    assert!(
        (expected.yaw - away_yaw).cos() > 0.99,
        "test pad does not face away from counter"
    );
    eprintln!(
        "TALK_WALK NPC={number} camera_yaw={camera_yaw} away_yaw={away_yaw} sticks={sticks:?} prior_heading_dot_away={}",
        (camera_yaw - away_yaw).cos()
    );
    session.set_pad_state(movement_pad);
    // Allow the authored motion33 startup/turn clip (20 frames) and its
    // successor to run before asserting locomotion resumed.
    for elapsed in 1..=45 {
        session.run()?;
        if matches!(elapsed, 15 | 30 | 45) {
            let hero = session
                .world()
                .actors
                .iter()
                .find(|a| a.number == 1)
                .unwrap();
            eprintln!(
                "TALK_WALK_STEP NPC={number} elapsed={elapsed} pos={:?} motion={:?} frame={} root={:?} reflect={}",
                hero.placement,
                hero.anim.running().map(|clip| clip.index),
                hero.anim.counter(),
                hero.animation.root_delta,
                hero.render.differential_motion
            );
        }
    }
    let after = session
        .world()
        .actors
        .iter()
        .find(|a| a.number == 1)
        .unwrap()
        .placement
        .position;
    if before == after {
        let world = session.world();
        let hero = world.actors.iter().find(|a| a.number == 1).unwrap();
        eprintln!(
            "TALK_MOVEMENT_BLOCK NPC={number} flags0={} flags99={} seeded0={} seeded99={} talk_window={} rebuild={} transition={:?} hero_anim={:?} lasting={:?} root={:?} collision={:?} windows={:?}",
            session.interpreter().flags.get(0),
            session.interpreter().flags.get(99),
            world.session_seed.as_ref().unwrap().state.flags.get(0),
            world.session_seed.as_ref().unwrap().state.flags.get(99),
            world.talk.runtime.window_open(),
            world.persons.rebuild_stage,
            world.map.time_transition,
            hero.anim,
            hero.animation.field_lasting,
            hero.animation.root_delta,
            hero.floor,
            world.messages.windows.processes()
        );
    }
    assert_ne!(
        before, after,
        "overworld movement stayed locked after dialogue"
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn thanos_authored_enable_prologue_allows_dialogue_and_recovery() -> io::Result<()> {
    source_talk(
        32,
        504,
        1,
        false,
        [104.573685, -0.50000167, 131.38333],
        6.332851,
    )
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn shop_authored_enable_prologue_allows_shop_and_recovery() -> io::Result<()> {
    source_talk(117, 742, 2, true, [-140.35759, 0.0, 83.68396], 4.265516)
}
