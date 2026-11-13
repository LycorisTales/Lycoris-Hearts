use lycoris_core::GameBuild;
use lycoris_engine::{
    commands::{DecodedCommand, request::EngineRequest},
    world::{
        EventAssets, PlaybackPolicy, World,
        clock::{
            ClockWrite, DAY_TICKS, DayArgument, HOUR_TICKS, MINUTE_TICKS, TimeFields, TimeParts,
            WRAP_TICKS, WorldClock, command_11, command_12, command_c5,
        },
    },
};
use std::io;

struct NoAssets;
impl EventAssets for NoAssets {}

fn command(opcode: u8, argument: u8, operands: &[u32]) -> DecodedCommand {
    DecodedCommand {
        offset: 0,
        header: u32::from(opcode)
            | (u32::from(operands.len() as u8) << 8)
            | (u32::from(argument) << 16),
        opcode,
        argument,
        operand_count: operands.len() as u8,
        keep_going: true,
        operands: operands.to_vec(),
    }
}

fn world_with(clock: WorldClock) -> World {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.map.world_clock = clock;
    world
}

fn apply(world: &mut World, command: &DecodedCommand) -> io::Result<()> {
    let request = lycoris_engine::world::clock::decode(command)?;
    let mut assets = NoAssets;
    world.execute(
        &mut assets,
        EngineRequest::WorldClock {
            origin: lycoris_engine::commands::request::RequestOrigin {
                tick: 1,
                slot: 0,
                mode: 3,
                script: 0,
            },
            request,
            event_value: None,
        },
    )
}

// ---------------------------------------------------------------------------
// The advance
// ---------------------------------------------------------------------------

#[test]
fn the_advance_adds_sixty_ticks_a_run_to_a_running_counter() {
    let mut clock = WorldClock {
        running: [true, true],
        ..WorldClock::default()
    };
    clock.advance(1.0);
    assert_eq!(clock.counters, [60, 60], "one in-game second per Run");
    // A day is 86,400 Runs; 60 Runs is one in-game minute.
    for _ in 1..60 {
        clock.advance(1.0);
    }
    assert_eq!(clock.counters[0], MINUTE_TICKS);

    let mut clock = WorldClock {
        running: [true, false],
        ..WorldClock::default()
    };
    clock.advance(0.5);
    assert_eq!(clock.counters, [30, 0]);
    clock.advance(0.008);
    assert_eq!(clock.counters[0], 30, "0.48 truncates to 0");
    assert_eq!(WorldClock::sync_delta(1.0), 60);
    assert_eq!(WorldClock::sync_delta(0.0), 0);
}

/// A stopped counter does not move, and neither gate is assumed open:
/// the clock's enable bit and the counter's own running bit both have to be set.
#[test]
fn a_stopped_counter_does_not_advance() {
    let mut clock = WorldClock::default();
    assert!(!clock.running[0], "the unstated default is stopped");
    clock.advance(1.0);
    assert_eq!(clock.counters, [0, 0]);
    clock.running = [true, true];
    clock.enabled = false;
    clock.advance(1.0);
    assert_eq!(clock.counters, [0, 0], "the clock's enable bit gates both");
    assert!(!clock.runnable(0) && !clock.runnable(1));
}

#[test]
fn the_counter_wraps_at_three_hundred_and_sixty_five_days() {
    let mut clock = WorldClock {
        counters: [WRAP_TICKS as i32 - 30, 0],
        running: [true, false],
        ..WorldClock::default()
    };
    clock.advance(1.0);
    assert_eq!(clock.counters[0], 30);
    assert!(clock.counters[0] >= 0);
}

// ---------------------------------------------------------------------------
// The script writers
// ---------------------------------------------------------------------------

#[test]
fn command_12_sets_the_time_from_its_packed_operand() -> io::Result<()> {
    // day 2, hour 7, minute 0, second 0, frame 0.
    let word = (2u32 << 23) | (7 << 18);
    let decoded = command_12(&command(0x12, 0b0000_0001, &[word]))?;
    assert_eq!(decoded.index, 0);
    assert_eq!(
        decoded.write,
        ClockWrite::SetTime(TimeFields {
            day: 2,
            hour: 7,
            minute: 0,
            second: 0,
            frame: 0,
        })
    );
    let mut world = world_with(WorldClock::default());
    apply(&mut world, &command(0x12, 0b0000_0001, &[word]))?;
    assert_eq!(
        world.map.world_clock.counters[0],
        2 * DAY_TICKS + 7 * HOUR_TICKS
    );

    // Every sentinel set: nothing is replaced.
    let keep = 0x1ffu32 << 23 | 0x1f << 18 | 0x3f << 12 | 0x3f << 6 | 0x3f;
    let decoded = command_12(&command(0x12, 0b0000_0001, &[keep]))?;
    assert_eq!(decoded.write, ClockWrite::SetTime(TimeFields::KEEP));
    let before = world.map.world_clock.counters;
    apply(&mut world, &command(0x12, 0b0000_0001, &[keep]))?;
    assert_eq!(world.map.world_clock.counters, before);
    Ok(())
}

#[test]
fn command_11_pushes_and_pops_the_time_environment() -> io::Result<()> {
    let decoded = command_11(&command(0x11, 0, &[1, 2]))?;
    assert!(!decoded.pop && decoded.time && decoded.select == 2);

    let mut world = world_with(WorldClock {
        counters: [8_538_780, 0],
        running: [true, false],
        ..WorldClock::default()
    });
    // Control 2 of the time push enables the clock; the selector stays unchanged.
    apply(&mut world, &command(0x11, 0, &[1, 2]))?;
    assert_eq!(world.map.world_clock.selected, 0);
    assert!(world.map.world_clock.enabled);
    assert!(world.map.world_clock.saved.is_some());

    world.map.world_clock.counters[0] = 0;
    apply(&mut world, &command(0x11, 0, &[1, 2]))?;
    assert_eq!(
        world.map.world_clock.saved.map(|saved| saved.counters[0]),
        Some(8_538_780)
    );
    // Pop restores both counters, the selector and both enables.
    apply(&mut world, &command(0x11, 1, &[1, 0]))?;
    assert_eq!(world.map.world_clock.counters[0], 8_538_780);
    assert_eq!(world.map.world_clock.selected, 0);
    assert!(world.map.world_clock.running[0]);
    assert!(world.map.world_clock.saved.is_none());
    // An empty mask leaves the clock alone without a missing-owner report.
    apply(&mut world, &command(0x11, 1, &[0, 0]))?;
    assert!(
        !world
            .diagnostics()
            .iter()
            .any(|event| event.code == "session.clock.save_environment_partial")
    );
    Ok(())
}

#[test]
fn command_c5_writes_the_day_and_arms_the_transition() -> io::Result<()> {
    // halfword 3 -> day 2; both byte sentinels -> "the clock's own".
    let decoded = command_c5(&command(0xc5, 1, &[0x0003_ffff]))?;
    assert_eq!(decoded.day, Some(DayArgument::Absolute(3)));
    assert_eq!(decoded.target_hour, None);
    assert_eq!(decoded.target_minute, None);

    assert_eq!(decoded.mode_argument, 1);
    assert_eq!(decoded.transition_mode, 3);

    let mut world = world_with(WorldClock {
        counters: [8_538_780, 0],
        // Command 0xC5 reads and writes counter 0 even when the selector
        // names the other.
        selected: 1,
        ..WorldClock::default()
    });
    world.application.flags_174 = 0xf3;
    apply(&mut world, &command(0xc5, 1, &[0x0003_ffff]))?;
    assert_eq!(world.application.flags_174, 0xff);
    let parts = TimeParts::split(world.map.world_clock.counters[0]);
    assert_eq!(
        (parts.day, parts.hour, parts.minute, parts.second),
        (2, 15, 31, 53),
        "day = halfword - 1, the rest kept"
    );
    assert_eq!(world.map.world_clock.counters[1], 0);
    // Halfword 0: no day write at all.
    let decoded = command_c5(&command(0xc5, 0, &[0x0000_0a07]))?;
    assert_eq!(decoded.day, None);
    assert_eq!(decoded.target_hour, Some(10));
    assert_eq!(decoded.target_minute, Some(7));
    assert_eq!(decoded.transition_mode, 1);
    let before = world.map.world_clock.counters;
    apply(&mut world, &command(0xc5, 0, &[0x0000_0a07]))?;
    assert_eq!(world.application.flags_174, 0xf7);
    assert_eq!(world.map.world_clock.counters, before);
    // 0xFFFF keeps the clock's own day, so `day - 1` steps one day back.
    let decoded = command_c5(&command(0xc5, 2, &[0xffff_ffff]))?;
    assert_eq!(decoded.day, Some(DayArgument::Current));
    apply(&mut world, &command(0xc5, 2, &[0xffff_ffff]))?;
    assert_eq!(world.application.flags_174, 0xfb);
    assert_eq!(TimeParts::split(world.map.world_clock.counters[0]).day, 1);
    assert!(
        world
            .diagnostics()
            .iter()
            .any(|event| event.code == "session.clock.transition_armed")
    );
    let Some(armed) = world.map.time_transition else {
        panic!("c5 arms the transition");
    };
    // The last c5's targets: both sentinels, so the clock's own 15:31.
    assert_eq!((armed.target_hour, armed.target_minute), (15, 31));

    assert_eq!((armed.step, armed.sub_state), (2, 0));
    Ok(())
}

// ---------------------------------------------------------------------------
// The readers
// ---------------------------------------------------------------------------

fn field_run(world: &mut World) -> io::Result<()> {
    let next = world.tick() + 1;
    world.set_tick(next);
    world.advance_world_clock(1.0);
    world.run_time_transition()
}

#[test]
fn the_transition_produces_the_savestates_counter() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    // 500/13's operand: day 0xFFFF (the clock's own), hour 6, minute 55.
    let decoded = command_c5(&command(0xc5, 0, &[0xffff_0637]))?;
    assert_eq!(decoded.day, Some(DayArgument::Current));
    assert_eq!(decoded.target_hour, Some(6));
    assert_eq!(decoded.target_minute, Some(55));
    // Mode 1: no fade, and state 10 skips state 11.
    assert_eq!(decoded.transition_mode, 1);
    apply(&mut world, &command(0xc5, 0, &[0xffff_0637]))?;
    // `day - 1` on a day-0 clock is the engine's own keep, so nothing moved yet.
    assert_eq!(world.map.world_clock.counters[0], 0);

    let mut runs = 0u32;
    while world.map.time_transition.is_some() {
        field_run(&mut world)?;
        runs += 1;
        assert!(runs < 64, "the transition must terminate");
    }
    assert_eq!(
        world.map.world_clock.counters[0], 6_678_000,
        "day 1 06:55:00.00, the value both 500/13 savestates hold"
    );
    let parts = TimeParts::split(world.map.world_clock.counters[0]);
    assert_eq!(
        (
            parts.day,
            parts.hour,
            parts.minute,
            parts.second,
            parts.frame
        ),
        (1, 6, 55, 0, 0)
    );
    let frame = WorldClock::day_frame_of(world.map.world_clock.counters[0]);
    assert!(
        (frame - 34.2952).abs() < 1e-3,
        "the ambient day frame is 34.2952, not 0: {frame}"
    );
    Ok(())
}

#[test]
fn a_running_counter_is_frozen_for_the_whole_transition() -> io::Result<()> {
    let mut world = World::new(
        GameBuild::Usa,
        PlaybackPolicy {
            world_clock_start_ticks: Some(0),
            world_clock_running: true,
            ..PlaybackPolicy::default()
        },
    );
    world.set_tick(1);
    world.advance_world_clock(1.0);
    assert_eq!(world.map.world_clock.counters[0], 60, "one second a Run");
    apply(&mut world, &command(0xc5, 0, &[0xffff_0637]))?;
    let mut seen = Vec::new();
    while world.map.time_transition.is_some() {
        field_run(&mut world)?;
        seen.push(world.map.world_clock.counters[0]);
    }

    let mut distinct = seen.clone();
    distinct.dedup();
    assert_eq!(
        distinct,
        vec![60, 6_678_000],
        "the counter must be frozen and then jump once: {seen:?}"
    );
    assert_eq!(world.map.world_clock.counters[0], 6_678_000);
    assert!(
        world
            .diagnostics()
            .iter()
            .any(|event| event.code == "session.clock.transition_halts_counters")
    );
    Ok(())
}

#[test]
fn the_time_transition_freezes_the_map_animation_counter() -> io::Result<()> {
    use lycoris_engine::world::map_animation::HALT_SCENE_ENVIRONMENT;
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());

    world.map.animation.setting_map();
    for _ in 0..100 {
        world.map.animation.run(1.0);
    }
    assert_eq!(world.map.animation.frame, 100.0);

    apply(&mut world, &command(0xc5, 0, &[0xffff_0637]))?;
    let mut runs = 0u32;
    let mut halted_runs = 0u32;
    while world.map.time_transition.is_some() {
        let next = world.tick() + 1;
        world.set_tick(next);
        world.advance_world_clock(1.0);
        world.run_time_transition()?;
        world.run_background(&mut NoAssets, 1.0)?;
        if world.map.animation.halt & HALT_SCENE_ENVIRONMENT != 0 {
            halted_runs += 1;
            assert_eq!(
                world.map.animation.evaluated,
                Some(99.0),
                "a halted stage retains the previously evaluated pose"
            );
        }
        runs += 1;
        assert!(runs < 128, "the transition must terminate");
    }
    assert!(halted_runs > 0, "the transition halts at least one Run");
    // Every halted Run cost the counter nothing.
    assert_eq!(
        world.map.animation.frame,
        100.0 + (runs - halted_runs) as f32
    );
    assert_eq!(world.map.animation.halt, 0, "PopMapAnimation restores it");
    Ok(())
}
