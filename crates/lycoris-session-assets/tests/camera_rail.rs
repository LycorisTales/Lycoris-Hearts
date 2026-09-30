#![allow(clippy::excessive_precision, clippy::inconsistent_digit_grouping)]
use lycoris_engine::camera_rail::{RailTable, calcu_frame};
use lycoris_engine::world::EventAssets;
use lycoris_session_assets::SourceAssets;
use std::{io, path::Path};

/// One savestate's live rail words.
struct ConsoleRail {
    name: &'static str,
    map: u32,
    player: [f32; 3],
    frame: f32,
    distance: f32,
    eye: [f32; 3],
    target: [f32; 3],
    /// `[rail+0x28]`'s two control points, so a decode that finds different
    /// ones fails here and not three assertions later.
    points: [([f32; 3], f32); 2],
}

const CONSOLE: [ConsoleRail; 3] = [
    ConsoleRail {
        name: "401_01 - Jack Camera",
        map: 507,
        player: [316.86124, -34.959_50, -184.994_06],
        frame: 0.0,
        distance: 144.805_65,
        eye: [7.652_832, -361.255_77, -1322.250_6],
        target: [240.822_27, -134.902_91, -115.725_08],
        points: [
            ([240.822_27, -134.902_91, -115.725_08], 0.0),
            ([-735.364_2, -134.902_91, -115.725_08], 300.0),
        ],
    },
    ConsoleRail {
        name: "401_01 - Jack Camera 2",
        map: 504,
        player: [-221.583_74, -0.5, 159.021_73],
        frame: 74.779_49,
        distance: 108.444_04,
        eye: [-206.192_87, -378.093_99, -1398.123_5],
        target: [-233.617_9, -73.312_74, 80.245_766],
        points: [
            ([245.194_9, -73.312_74, 20.680_84], 0.0),
            ([-1675.705_1, -73.312_74, 259.643_49], 300.0),
        ],
    },
    ConsoleRail {
        name: "401_01 - Jack Camera 3",
        map: 504,
        player: [64.0, -0.5, 102.0],
        frame: 29.421_007,
        distance: 93.294_785,
        eye: [-2.425_903_3, -378.094_09, -1374.271],
        target: [56.812_35, -73.312_75, 44.115_967],
        points: [
            ([245.194_9, -73.312_74, 20.680_84], 0.0),
            ([-1675.705_1, -73.312_74, 259.643_49], 300.0),
        ],
    },
];

/// One world unit, the owner's acceptance width for eye and target.
const UNIT: f32 = 1.0;

const FRAME_LAG: f32 = 0.6;
const DISTANCE_LAG: f32 = 2.0;
/// [`FRAME_LAG`] carried onto the rail: map 504's rail covers 1920 units in
/// 300 frames, so 0.6 frames of lag is under four world units on the eye.
const EYE_LAG: f32 = 4.0;

fn close(actual: [f32; 3], expected: [f32; 3], tolerance: f32, what: &str) {
    for lane in 0..3 {
        assert!(
            (actual[lane] - expected[lane]).abs() <= tolerance,
            "{what}: lane {lane} is {} and the console holds {} (whole vectors {actual:?} vs \
             {expected:?})",
            actual[lane],
            expected[lane]
        );
    }
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn console_401_01_rail_frames_and_poses() -> io::Result<()> {
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, _build, _revision) = SourceAssets::open(Path::new(&path))?;
    for state in &CONSOLE {
        let table: std::sync::Arc<RailTable> = assets
            .camera_rail_table(Some(state.map))?
            .ok_or_else(|| io::Error::other(format!("map {} owns no rail table", state.map)))?;

        assert_eq!(
            table.cameras.len(),
            1,
            "map {} registered {} rail cameras; the savestate's rail camera total control+0x04 is 1",
            state.map,
            table.cameras.len()
        );
        let facts = &table.cameras[0];
        assert_eq!(facts.index, 1, "map {} rail is RailCam01", state.map);
        assert_eq!(
            facts.points.len(),
            state.points.len(),
            "map {}: [rail+0x30] is {} on the console",
            state.map,
            state.points.len()
        );
        for (slot, (position, frame)) in state.points.iter().enumerate() {
            close(
                facts.points[slot].position,
                *position,
                0.01,
                &format!("{}: control point {slot}", state.name),
            );
            assert!(
                (facts.points[slot].frame - frame).abs() <= 0.001,
                "{}: control point {slot} frame is {} and the console holds {frame}",
                state.name,
                facts.points[slot].frame
            );
        }

        assert!(!facts.closed(), "{}: [rail+0x22] is 0", state.name);

        let map = Some(state.map);
        let solve = calcu_frame(&table, state.player, None, |camera, frame| {
            assets
                .camera_rail_sample(map, camera, frame)
                .ok()
                .flatten()
                .map(|pose| pose.target)
        })
        .ok_or_else(|| io::Error::other(format!("{}: CalcuFrame answered nothing", state.name)))?;
        assert_eq!(solve.camera, 0);
        assert_eq!(solve.index, 1);
        assert!(
            !solve.rounds_exhausted,
            "{}: CalcuFrame hit the port's round cap",
            state.name
        );

        eprintln!(
            "M4RAIL {}: frame {} (console {}) distance {} (console {}) rounds {}",
            state.name, solve.frame, state.frame, solve.distance, state.distance, solve.rounds
        );
        assert!(
            (solve.frame - state.frame).abs() <= FRAME_LAG,
            "{}: CalcuFrame chose frame {} and the console holds {}",
            state.name,
            solve.frame,
            state.frame
        );
        assert!(
            (solve.distance - state.distance).abs() <= DISTANCE_LAG,
            "{}: CalcuFrame's distance is {} and the console holds {}",
            state.name,
            solve.distance,
            state.distance
        );

        let at_console = assets
            .camera_rail_sample(map, solve.camera, state.frame)?
            .ok_or_else(|| io::Error::other(format!("{}: no pose", state.name)))?;
        let at_console = lycoris_engine::camera_rail::rail_pose(facts, Some(at_console));
        close(
            at_console.camera,
            state.eye,
            UNIT,
            &format!("{}: eye at the console's own frame", state.name),
        );
        close(
            at_console.target,
            state.target,
            UNIT,
            &format!("{}: target at the console's own frame", state.name),
        );

        // (b) The solve and the pose together. This carries the same one-Run
        // lag the frame does, multiplied by how far this rail travels per
        // frame (about 6.4 world units on map 504's 1920-unit, 300-frame rail).
        let solved = assets
            .camera_rail_sample(map, solve.camera, solve.frame)?
            .ok_or_else(|| io::Error::other(format!("{}: no pose", state.name)))?;
        let solved = lycoris_engine::camera_rail::rail_pose(facts, Some(solved));
        eprintln!(
            "M4RAIL {}: eye {:?} (console {:?}) target {:?} (console {:?})",
            state.name, solved.camera, state.eye, solved.target, state.target
        );
        close(
            solved.camera,
            state.eye,
            EYE_LAG,
            &format!("{}: eye at the solved frame", state.name),
        );
        close(
            solved.target,
            state.target,
            EYE_LAG,
            &format!("{}: target at the solved frame", state.name),
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn original_401_01_enters_rail_mode_and_follows_the_player() -> io::Result<()> {
    use lycoris_engine::{
        camera_runtime::CameraMode,
        flags::EventFlags,
        rng::EngineRandom,
        session::{
            DiscoveryLimits, EventEntry, LAYOUT_VERSION, PlaybackSession, PreparedEvent,
            PreparedIdentity, SessionOptions,
        },
    };

    const MATCHED: [(u64, u32, f32); 3] =
        [(600, 507, 206.0), (932, 504, 177.0), (1140, 504, 385.0)];
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, build, revision) = SourceAssets::open(Path::new(&path))?;
    let payload = assets
        .payload(false, 401, 1)?
        .ok_or_else(|| io::Error::other("401/1 absent"))?;
    let prepared = PreparedEvent::discover_with_maps(
        PreparedIdentity {
            source_revision: revision,
            build,
            semantic_version: env!("CARGO_PKG_VERSION"),
            layout_version: LAYOUT_VERSION,
        },
        EventEntry {
            file: 401,
            script: 1,
            mode: 1,
            schedule_percent: 0.0,
        },
        payload,
        DiscoveryLimits::default(),
        |map, mode, script| match (map, mode) {
            (_, 1) => assets.payload(false, 401, script),
            (Some(map), 3) => {
                // The same preparation contract `session-run` keeps: a map a
                // nested mode-3 start names is prepared before the session
                // starts, so no Run pays a cold cache miss.
                assets.prepare_map_for_script(map, || false)?;
                assets.map_script(map, script)
            }
            _ => Ok(None),
        },
    )?;
    assets.prewarm(&prepared.dependencies, || false)?;
    let options = SessionOptions::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(0));
    let mut session = PlaybackSession::start(prepared, Box::new(assets), options)?;
    let mut rail_ticks = 0u32;
    let mut distinct_eyes = std::collections::BTreeSet::new();
    let mut matched = 0usize;
    for tick in 1..=1200u64 {
        session.run_once()?;
        let world = session.world();
        let rail = world.camera_system.system.mode() == CameraMode::Rail;
        if rail {
            rail_ticks += 1;
            if let Some(frame) = world.camera_system.frame {
                distinct_eyes.insert(frame.eye.map(f32::to_bits));
            }
        }
        let Some(&(_, map, counter)) = MATCHED.iter().find(|(at, _, _)| *at == tick) else {
            continue;
        };
        matched += 1;
        assert_eq!(
            world.map.displayed,
            Some(map),
            "tick {tick} must display map {map} to match the savestate"
        );
        assert_eq!(
            world.map.animation.frame, counter,
            "tick {tick} must hold background+0x718 = {counter}"
        );
        assert!(
            rail,
            "tick {tick} (map {map}, background+0x718 {counter}) must be in camera mode 3; the savestate's [[]+0x1514]+0x00 is 3"
        );
        let solve = world
            .camera_system
            .rail_solve
            .unwrap_or_else(|| panic!("mode 3 with no CalcuFrame answer"));
        let frame = world
            .camera_system
            .frame
            .unwrap_or_else(|| panic!("mode 3 produced no CameraFrame"));
        eprintln!(
            "M4RAIL matched tick={tick} map={map} counter={counter} rail={} frame={} eye={:?}              target={:?}",
            solve.index, solve.frame, frame.eye, frame.target
        );
    }
    assert_eq!(matched, MATCHED.len(), "every matched tick must be reached");
    assert!(
        rail_ticks > 0,
        "401/1 never reached mode 3; setting map's move camera rail and opcode 0x51 mode 3 both arm it on the console"
    );
    assert!(
        distinct_eyes.len() > 1,
        "the rail camera must move during the run ({rail_ticks} rail tick(s))"
    );
    eprintln!(
        "M4RAIL rail_ticks={rail_ticks} distinct_eyes={}",
        distinct_eyes.len()
    );
    Ok(())
}

/// The supplied `Camera Transition 1.p2s` freezes map 740 while the native
/// four-controller blend is live: RailCam01 is current, elapsed is 20.0 and
/// duration is 60.0. At that exact position, prove the authored collision
/// camera word overrides the nearer rail, then require World::run_camera to
/// expose the same continuous switch lifecycle.
#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn map_740_world_switches_rail_shots_through_the_retail_blend() -> io::Result<()> {
    use lycoris_engine::{
        actors::CreateOutcome,
        camera_rail::rail_pose,
        placement::Vector3,
        world::{PlaybackPolicy, World},
    };

    const MAP: u32 = 740;
    const WITNESS_PLAYER: [f32; 3] = [-3023.3994, -284.09625, -1442.9026];
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, build, _revision) = SourceAssets::open(Path::new(&path))?;
    assert!(
        assets.prepare_map_load(MAP)?,
        "SourceAssets must prepare the complete map before a World timeline"
    );
    let table = assets
        .camera_rail_table(Some(MAP))?
        .ok_or_else(|| io::Error::other("map 740 owns no rail table"))?;
    assert_eq!(
        table.cameras.len(),
        2,
        "the supplied state holds rail camera total control+0x04 = 2"
    );
    let ground = assets
        .ground_height(Some(MAP), WITNESS_PLAYER)?
        .ok_or_else(|| io::Error::other("map 740 refused the witness ground query"))?;
    assert_eq!(
        ground.camera_payload, 0x0200_0001,
        "the supplied collision class +0x18 is the authored map camera word"
    );

    // Without the collision-camera priority, ordinary distance selects the
    // second rail at this exact position. The supplied native state instead
    // holds forced array index 0 and RailCam01 current.
    let unrestricted = calcu_frame(&table, WITNESS_PLAYER, None, |camera, frame| {
        assets
            .camera_rail_sample(Some(MAP), camera, frame)
            .ok()
            .flatten()
            .map(|pose| pose.target)
    })
    .ok_or_else(|| io::Error::other("map 740 refused the unrestricted witness solve"))?;
    assert_eq!(
        table.cameras[unrestricted.camera].index, 2,
        "distance alone selects RailCam02 at the supplied position"
    );
    let forced = table
        .cameras
        .iter()
        .position(|facts| facts.index == (ground.camera_payload & 0xff) as u8)
        .ok_or_else(|| io::Error::other("camera landscape names no registered rail"))?;
    assert_eq!(
        forced, 0,
        "native rail camera total control+0x06 is array index 0"
    );
    let witness = calcu_frame(&table, WITNESS_PLAYER, Some(forced), |camera, frame| {
        assets
            .camera_rail_sample(Some(MAP), camera, frame)
            .ok()
            .flatten()
            .map(|pose| pose.target)
    })
    .ok_or_else(|| io::Error::other("map 740 refused the forced witness solve"))?;
    assert_eq!(
        table.cameras[witness.camera].index, 1,
        "collision camera word 0x02000001 forces RailCam01"
    );

    let mut world = World::new(build, PlaybackPolicy::default());
    world.map.displayed = Some(MAP);
    let CreateOutcome::Created(jack) = world.actors.create(1, 0, None, 0)? else {
        return Err(io::Error::other("the world refused Jack"));
    };
    let Some(actor) = world.actors.get_mut(jack) else {
        return Err(io::Error::other("Jack disappeared"));
    };
    actor.placement.position =
        Vector3::new(WITNESS_PLAYER[0], WITNESS_PLAYER[1], WITNESS_PLAYER[2]);
    world.camera_system.system.move_camera_rail(true);
    world.run_camera(&mut assets, 1.0)?;
    assert_eq!(
        world.camera_system.rail_current,
        Some(unrestricted.camera),
        "with no collision camera word World follows the distance winner"
    );
    assert_eq!(world.camera_system.rail_forced, None);
    let outgoing = world
        .camera_system
        .frame
        .ok_or_else(|| io::Error::other("the unrestricted rail produced no frame"))?;

    let Some(actor) = world.actors.get_mut(jack) else {
        return Err(io::Error::other(
            "Jack disappeared before the priority boundary",
        ));
    };
    actor.floor.land_camera = ground.camera_payload;
    world.run_camera(&mut assets, 1.0)?;
    assert_eq!(world.camera_system.rail_forced, Some(forced));
    assert_eq!(world.camera_system.rail_current, Some(witness.camera));
    let first = world
        .camera_system
        .frame
        .ok_or_else(|| io::Error::other("the switch produced no frame"))?;
    assert_eq!(first.eye, outgoing.eye);
    assert_eq!(first.target, outgoing.target);
    assert_eq!(
        world
            .camera_system
            .rail_transition
            .as_ref()
            .map(|transition| (transition.elapsed(), transition.duration())),
        Some((1.0, 60.0))
    );

    for _ in 0..29 {
        world.run_camera(&mut assets, 1.0)?;
    }
    let middle = world
        .camera_system
        .frame
        .ok_or_else(|| io::Error::other("the blend produced no middle frame"))?;
    let solve = world
        .camera_system
        .rail_solve
        .ok_or_else(|| io::Error::other("the forced rail produced no solve"))?;
    let sampled = assets
        .camera_rail_sample(Some(MAP), solve.camera, solve.frame)?
        .ok_or_else(|| io::Error::other("the forced rail produced no pose"))?;
    let direct = rail_pose(&table.cameras[solve.camera], Some(sampled));
    let distance = |a: [f32; 3], b: [f32; 3]| {
        ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
    };
    assert!(distance(middle.eye, outgoing.eye) > 1.0);
    assert!(distance(middle.eye, direct.camera) > 1.0);

    for _ in 0..30 {
        world.run_camera(&mut assets, 1.0)?;
    }
    assert!(world.camera_system.rail_transition.is_none());
    world.run_camera(&mut assets, 1.0)?;
    let final_frame = world
        .camera_system
        .frame
        .ok_or_else(|| io::Error::other("the direct forced rail produced no frame"))?;
    close(final_frame.eye, direct.camera, 0.01, "map 740 direct eye");
    close(
        final_frame.target,
        direct.target,
        0.01,
        "map 740 direct target",
    );
    Ok(())
}
