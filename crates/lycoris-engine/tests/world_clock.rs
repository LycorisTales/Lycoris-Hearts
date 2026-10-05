use lycoris_core::GameBuild;
use lycoris_engine::flags::EventFlags;
use lycoris_engine::{
    commands::{DecodedCommand, request::EngineRequest},
    world::{
        EventAssets, PlaybackPolicy, World,
        clock::{
            ClockCommand, ClockWrite, DAY_TICKS, DayArgument, HOUR_TICKS, MINUTE_TICKS,
            SECOND_TICKS, TimeFields, TimeParts, WRAP_TICKS, WorldClock, command_11, command_12,
            command_13, command_c5, condition_left,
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
// Units
// ---------------------------------------------------------------------------

#[test]
fn the_units_are_the_engine_constants() {
    assert_eq!(SECOND_TICKS, 60);
    assert_eq!(MINUTE_TICKS, 60 * SECOND_TICKS);
    assert_eq!(HOUR_TICKS, 60 * MINUTE_TICKS);
    assert_eq!(HOUR_TICKS, 0x0003_4BC0);
    assert_eq!(DAY_TICKS, 24 * HOUR_TICKS);
    assert_eq!(DAY_TICKS, 0x004F_1A00);

    assert_eq!(WRAP_TICKS, 0x70C8_1200);
    assert_eq!(WRAP_TICKS, 365 * DAY_TICKS as u32);

    assert_eq!(lycoris_engine::commands::flow::DAY_CLOCK_TICKS, DAY_TICKS);
}

/// `1 - Map6`'s live counter splits into the wall-clock time the debug HUD
/// prints, and back again.
#[test]
fn a_live_counter_splits_into_a_wall_clock_time() {
    let parts = TimeParts::split(8_538_780);
    assert_eq!(
        (
            parts.day,
            parts.hour,
            parts.minute,
            parts.second,
            parts.frame
        ),
        (1, 15, 31, 53, 0)
    );
    let mut clock = WorldClock::default();
    clock.set_time(
        0,
        TimeFields {
            day: 1,
            hour: 15,
            minute: 31,
            second: 53,
            frame: 0,
        },
    );
    assert_eq!(clock.counters[0], 8_538_780);
    // And the day frame the ambient channel is sampled at.
    assert!(
        (clock.day_frame() - 77.0098).abs() < 1e-3,
        "{}",
        clock.day_frame()
    );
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
/// `[cfg+0x00]` bit 28 and the counter's own bit 30/31 both have to be set.
#[test]
fn a_stopped_counter_does_not_advance() {
    let mut clock = WorldClock::default();
    assert!(!clock.running[0], "the unstated default is stopped");
    clock.advance(1.0);
    assert_eq!(clock.counters, [0, 0]);
    clock.running = [true, true];
    clock.enabled = false;
    clock.advance(1.0);
    assert_eq!(clock.counters, [0, 0], "[cfg+0x00] bit 28 gates both");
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

#[test]
fn a_session_run_advances_the_clock_once() {
    let mut world = world_with(WorldClock {
        running: [true, false],
        ..WorldClock::default()
    });
    world.advance_world_clock(1.0);
    world.advance_world_clock(1.0);
    assert_eq!(world.map.world_clock.counters[0], 120);
    // Two gates of eight are modelled, and the session says so.
    assert!(
        world
            .diagnostics()
            .iter()
            .any(|event| event.code == "session.clock.enable_partially_owned")
    );
}

/// The starting counter is a session input, and an unstated one is reported.
#[test]
fn an_unstated_start_is_reported() {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    assert_eq!(world.map.world_clock.counters, [0, 0]);
    world.advance_world_clock(1.0);
    assert!(
        world
            .diagnostics()
            .iter()
            .any(|event| event.code == "session.clock.start_unstated")
    );
    let stated = World::new(
        GameBuild::Usa,
        PlaybackPolicy {
            world_clock_start_ticks: Some(8_538_780),
            world_clock_running: true,
            ..PlaybackPolicy::default()
        },
    );
    assert_eq!(stated.map.world_clock.counters, [8_538_780, 0]);
    assert!(stated.map.world_clock.runnable(0));
}

#[test]
fn set_time_replaces_only_the_named_fields() {
    let mut clock = WorldClock {
        counters: [8_538_780, 0],
        ..WorldClock::default()
    };
    // Only the hour, so day 1 and 31:53.00 stay.
    clock.set_time(
        0,
        TimeFields {
            hour: 7,
            ..TimeFields::KEEP
        },
    );
    let parts = TimeParts::split(clock.counters[0]);
    assert_eq!(
        (parts.day, parts.hour, parts.minute, parts.second),
        (1, 7, 31, 53)
    );
    // `div a3, 24` / `mfhi`: an out-of-range hour wraps rather than refusing.
    clock.set_time(
        0,
        TimeFields {
            hour: 26,
            ..TimeFields::KEEP
        },
    );
    assert_eq!(TimeParts::split(clock.counters[0]).hour, 2);

    let before = clock.counters;
    clock.set_time(
        2,
        TimeFields {
            hour: 0,
            ..TimeFields::KEEP
        },
    );
    assert_eq!(clock.counters, before);

    clock.selected = 1;
    clock.set_time(
        -1,
        TimeFields {
            day: 3,
            hour: 0,
            minute: 0,
            second: 0,
            frame: 0,
        },
    );
    assert_eq!(clock.counters[1], 3 * DAY_TICKS);
}

// ---------------------------------------------------------------------------
// The script writers
// ---------------------------------------------------------------------------

#[test]
fn command_13_starts_and_stops_a_counter() -> io::Result<()> {
    let decoded = command_13(&command(0x13, 0b1000_0001, &[]))?;
    assert_eq!(decoded.index, 0);
    assert_eq!(decoded.enable, Some(true));
    assert!(!decoded.set_selected);

    let mut world = world_with(WorldClock::default());
    apply(&mut world, &command(0x13, 0b1000_0001, &[]))?;
    assert!(
        world.map.world_clock.running[0],
        "(arg>>6)&3 == 2 starts it"
    );
    apply(&mut world, &command(0x13, 0b0100_0001, &[]))?;
    assert!(!world.map.world_clock.running[0], "1 stops it");
    // arg & 0x20 also writes the selector; arg & 3 == 2 is counter 1.
    apply(&mut world, &command(0x13, 0b1010_0010, &[]))?;
    assert_eq!(world.map.world_clock.selected, 1);
    assert!(world.map.world_clock.running[1]);
    // (arg>>6)&3 == 0 leaves the enable alone.
    apply(&mut world, &command(0x13, 0b0000_0010, &[]))?;
    assert!(world.map.world_clock.running[1]);
    Ok(())
}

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
fn command_12_moves_the_counter_through_an_event_value() -> io::Result<()> {
    let decoded = command_12(&command(0x12, 0b0000_0101, &[42]))?;
    assert_eq!(decoded.write, ClockWrite::ToEventValue { value_id: 42 });
    let mut world = world_with(WorldClock {
        counters: [8_538_780, 0],
        ..WorldClock::default()
    });
    apply(&mut world, &command(0x12, 0b0000_0101, &[42]))?;
    assert_eq!(world.pending_event_values, vec![(42, 8_538_780u32)]);

    let decoded = command_12(&command(0x12, 0b0000_1001, &[42]))?;
    assert_eq!(decoded.write, ClockWrite::FromEventValue { value_id: 42 });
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
            request: ClockCommand::Write(decoded),
            event_value: Some(216_000),
        },
    )?;
    assert_eq!(world.map.world_clock.counters[0], 216_000);
    Ok(())
}

#[test]
fn command_12_restarts_schedules_and_refuses_a_day_beside_it() -> io::Result<()> {
    let word = (2u32 << 23) | (7 << 18);
    let decoded = command_12(&command(0x12, 0b0001_0001, &[word]))?;
    assert!(decoded.run_schedules);
    assert!(decoded.day_refused_by_schedule_bit);
    assert_eq!(
        decoded.write,
        ClockWrite::SetTime(TimeFields {
            day: -1,
            hour: 7,
            minute: 0,
            second: 0,
            frame: 0,
        })
    );
    let mut world = world_with(WorldClock {
        counters: [DAY_TICKS + 8 * HOUR_TICKS, 0],
        ..WorldClock::default()
    });
    world.persons.people[2].last_clock = 8 * HOUR_TICKS as u32;
    world.persons.people[2].current_time = 8 * HOUR_TICKS as u32;
    apply(&mut world, &command(0x12, 0b0001_0001, &[word]))?;
    assert_eq!(
        TimeParts::split(world.map.world_clock.counters[0]).day,
        1,
        "the day argument was dropped, not applied"
    );
    assert!(
        world
            .diagnostics()
            .iter()
            .any(|event| event.code == "session.clock.day_with_schedule_bit")
    );
    assert_eq!(world.persons.people[2].last_clock, 0);
    assert_eq!(world.persons.people[2].current_time, 0);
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
    // USA PushRadiTimeEnable control2 enables cfg+3 bit4; selector bit5 stays unchanged.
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
    // An empty native mask leaves the clock alone without a missing-owner report.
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
        // c5 reads and writes [cfg+0x08] even when bit 29 names the other.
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

#[test]
fn the_condition_left_keeps_only_the_named_parts() {
    let clock = 8_538_780;
    assert_eq!(condition_left(clock, 0x0), 0);
    assert_eq!(condition_left(clock, 0x1), 53 * SECOND_TICKS);
    assert_eq!(condition_left(clock, 0x2), 31 * MINUTE_TICKS);
    assert_eq!(condition_left(clock, 0x4), 15 * HOUR_TICKS);
    assert_eq!(condition_left(clock, 0x8), DAY_TICKS);
    assert_eq!(condition_left(clock, 0xf), clock);
    // Byte 0's high nibble is the counter selector and never reaches the sum.
    assert_eq!(condition_left(clock, 0x1f), clock);
}

#[test]
fn command_0d_selector_3_reads_the_selected_counter() {
    use lycoris_engine::commands::flow::clock_index;
    let mut clock = WorldClock {
        counters: [8_538_780, 216_000],
        ..WorldClock::default()
    };
    assert_eq!(clock.current(), 8_538_780);
    // (8_538_780 % 5_184_000) / 60 = 55_913 seconds into the day = 15:31:53.
    assert_eq!(clock_index(clock.current()), 55_913);
    assert_eq!(clock_index(clock.current()), 15 * 3600 + 31 * 60 + 53);
    clock.selected = 1;
    assert_eq!(clock.current(), 216_000);
    assert_eq!(clock_index(clock.current()), 3_600);
}

/// Ambient-channel day frames for the reference world-clock counters.
#[test]
fn the_day_frame_matches_every_savestate_counter() {
    // (stem, [cfg+0x08], the day frame console_compare resolves)
    for (ticks, frame) in [
        (8_538_780i32, 77.0098f32), // 1 - Map6
        (11_880_000, 34.7084),      // 2 - Nuevo NPC
        (8_531_640, 76.8459),       // 3 - Jacks Place
        (6_915_960, 39.7576),       // 4 - Map312
        (6_678_000, 34.2952),       // 5 / 6 - 500_13
        (8_509_680, 76.3418),       // 7 - 16x9 Map312
        (10_155_960, 114.1326),     // 8 - Nuevo Night
        (8_454_840, 75.0830),       // 9 - Title Card Battle
        (2_808_000, 64.4584),       // both Motion Checkers, day 0 13:00:00
    ] {
        let got = WorldClock::day_frame_of(ticks);
        assert!(
            (got - frame).abs() < 1e-3,
            "{ticks} -> {got}, wanted {frame}"
        );
        assert!((0.0..=120.0).contains(&got));
    }
}

#[test]
fn the_transition_mode_ladder_is_the_engines() -> io::Result<()> {
    for (argument, mode) in [(0u8, 1u8), (1, 3), (2, 2), (3, 1)] {
        let decoded = command_c5(&command(0xc5, argument, &[0x0000_0000]))?;
        assert_eq!(decoded.mode_argument, argument & 3);
        assert_eq!(
            decoded.transition_mode, mode,
            "arg & 3 = {argument} maps to mode {mode}"
        );
    }
    // The high bits of the argument byte are not the mode.
    assert_eq!(
        command_c5(&command(0xc5, 0x80, &[0]))?.transition_mode,
        command_c5(&command(0xc5, 0x00, &[0]))?.transition_mode
    );
    Ok(())
}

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
fn the_target_is_absolute_whatever_the_start_is() -> io::Result<()> {
    for start in [0i32, 2_808_000, 8_538_780, 10_155_960] {
        let mut world = World::new(
            GameBuild::Usa,
            PlaybackPolicy {
                world_clock_start_ticks: Some(start),
                ..PlaybackPolicy::default()
            },
        );
        apply(&mut world, &command(0xc5, 0, &[0xffff_0637]))?;
        let mut runs = 0u32;
        while world.map.time_transition.is_some() {
            field_run(&mut world)?;
            runs += 1;
            assert!(runs < 64);
        }
        let parts = TimeParts::split(world.map.world_clock.counters[0]);
        assert_eq!(
            (parts.hour, parts.minute, parts.second, parts.frame),
            (6, 55, 0, 0),
            "start {start} still lands on 06:55:00.00"
        );
        let started = TimeParts::split(start).day;
        assert_eq!(
            parts.day,
            if started == 0 { 1 } else { started },
            "start {start} keeps the operand's day, and day 0 gains the added one"
        );
    }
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
fn mode_three_fades_and_mode_one_does_not() -> io::Result<()> {
    fn runs_for(argument: u8) -> io::Result<(u32, bool)> {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        apply(&mut world, &command(0xc5, argument, &[0xffff_0637]))?;
        let mut runs = 0u32;
        let mut faded = false;
        while world.map.time_transition.is_some() {
            field_run(&mut world)?;
            world.run_fade(1.0)?;
            runs += 1;
            faded |= world.fade_colors.iter().any(Option::is_some);
            assert!(runs < 128);
        }
        Ok((runs, faded))
    }
    let (mode_one, mode_one_faded) = runs_for(0)?;
    let (mode_three, mode_three_faded) = runs_for(1)?;
    assert!(!mode_one_faded, "mode 1 skips state 1's fade (0x003B7494)");
    assert!(mode_three_faded, "mode 3 runs it (0x003B74E4)");
    assert!(
        mode_three >= mode_one + lycoris_engine::world::clock::STEP4_FADE_FRAMES as u32,
        "mode 3 costs at least the fifteen fade frames: {mode_three} vs {mode_one}"
    );
    Ok(())
}

#[test]
fn the_load_knob_only_delays_state_five() -> io::Result<()> {
    let mut world = World::new(
        GameBuild::Usa,
        PlaybackPolicy {
            time_transition_frames: 20,
            ..PlaybackPolicy::default()
        },
    );
    apply(&mut world, &command(0xc5, 0, &[0xffff_0637]))?;
    let mut runs = 0u32;
    while world.map.time_transition.is_some() {
        field_run(&mut world)?;
        runs += 1;
        assert!(runs < 128);
    }
    assert!(runs > 20, "the twenty held ticks are spent: {runs}");
    assert_eq!(world.map.world_clock.counters[0], 6_678_000);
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

#[test]
fn command_45_without_a_name_writes_the_map_animation_counter() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.map.animation.setting_map();
    world.map.animation.run(1.0);
    assert_eq!(world.map.animation.frame, 1.0);

    // argument bits: 0 = a start-frame operand, (arg >> 3) & 3 = 0 = no name.
    let mut assets = NoAssets;
    let instruction = command(0x45, 0x01, &[0x0000_0001, 60.0f32.to_bits()]);
    world.execute(
        &mut assets,
        EngineRequest::Background(lycoris_engine::commands::request::BackgroundCommand {
            origin: lycoris_engine::commands::request::RequestOrigin {
                tick: 1,
                slot: 0,
                mode: 3,
                script: 0,
            },
            command: instruction,
        }),
    )?;
    assert_eq!(world.map.animation.frame, 60.0);
    world.map.animation.run(1.0);
    assert_eq!(world.map.animation.evaluated, Some(60.0));
    assert_eq!(world.map.animation.frame, 61.0);
    Ok(())
}

#[test]
fn command_46_without_a_name_stops_the_map_animation_clock() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.map.animation.setting_map();
    for _ in 0..10 {
        world.map.animation.run(1.0);
    }
    assert_eq!(world.map.animation.frame, 10.0);

    let mut assets = NoAssets;
    world.execute(
        &mut assets,
        EngineRequest::Background(lycoris_engine::commands::request::BackgroundCommand {
            origin: lycoris_engine::commands::request::RequestOrigin {
                tick: 1,
                slot: 0,
                mode: 3,
                script: 0,
            },

            command: command(0x46, 0x00, &[]),
        }),
    )?;
    assert_eq!(world.map.animation.speed, 0.0);
    // The stage still runs — the slot is settled and unhalted — but the frame
    // stops moving, so every map track holds the value it had.
    world.map.animation.run(1.0);
    assert_eq!(world.map.animation.evaluated, Some(10.0));
    assert_eq!(world.map.animation.frame, 10.0);
    Ok(())
}

#[test]
fn a_set_flag_0_or_99_freezes_both_counters() {
    let mut world = world_with(WorldClock {
        running: [true, true],
        ..WorldClock::default()
    });
    let mut flags = EventFlags::from_words([0; 256]);
    flags.set(0, true);
    world.advance_world_clock_gated(1.0, &flags);
    assert_eq!(
        world.map.world_clock.counters,
        [0, 0],
        "flag 0 freezes both"
    );
    flags.set(0, false);
    flags.set(99, true);
    world.advance_world_clock_gated(1.0, &flags);
    assert_eq!(
        world.map.world_clock.counters,
        [0, 0],
        "flag 99 freezes both"
    );
    flags.set(99, false);
    world.advance_world_clock_gated(1.0, &flags);
    assert_eq!(
        world.map.world_clock.counters,
        [60, 60],
        "clear, the clock runs"
    );
    assert!(
        world
            .diagnostics()
            .iter()
            .any(|event| event.code == "session.clock.event_flag_stops_counters")
    );
}
