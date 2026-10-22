#![allow(clippy::excessive_precision, clippy::inconsistent_digit_grouping)]
use lycoris_core::GameBuild;
use lycoris_engine::actors::CreateOutcome;
use lycoris_engine::camera_rail::{
    RAIL_GAP_EPSILON, RailCameraFacts, RailControlPoint, RailTable, RailTransition, solve_camera,
};
use lycoris_engine::camera_runtime::PosePair;
use lycoris_engine::checkpoint::WorldState;
use lycoris_engine::placement::Vector3;
use lycoris_engine::world::{EventAssets, PlaybackPolicy, World};
use std::{io, sync::Arc};

/// A straight rail of `count` points from `a` to `b`, keyed `0 .. last`.
fn straight(index: u8, a: [f32; 3], b: [f32; 3], count: usize, last: f32) -> RailCameraFacts {
    let points = (0..count)
        .map(|slot| {
            let s = slot as f32 / (count - 1) as f32;
            RailControlPoint {
                position: std::array::from_fn(|lane| a[lane] + s * (b[lane] - a[lane])),
                frame: s * last,
            }
        })
        .collect::<Vec<_>>();
    RailCameraFacts {
        index,
        points,
        target_rest: a,
        camera_rest: [0.0, 100.0, 0.0],
        camera_animated: true,
        target_animated: true,
    }
}

/// Sample a straight rail linearly, which is what a two-key channel with the
/// authored tangents of map 504's `RailCam01Target` evaluates to.
fn straight_sample(facts: &RailCameraFacts) -> impl Fn(f32) -> Option<[f32; 3]> + '_ {
    move |frame: f32| {
        let points = &facts.points;
        let last = points.last()?;
        let first = points.first()?;
        let span = last.frame - first.frame;
        let s = if span == 0.0 {
            0.0
        } else {
            ((frame - first.frame) / span).clamp(0.0, 1.0)
        };
        Some(std::array::from_fn(|lane| {
            first.position[lane] + s * (last.position[lane] - first.position[lane])
        }))
    }
}

#[test]
fn the_refinement_lands_on_the_nearest_point_of_the_rail() {
    let facts = straight(1, [0.0, 0.0, 0.0], [900.0, 0.0, 0.0], 4, 300.0);
    let sample = straight_sample(&facts);
    let answer =
        solve_camera(&facts, [450.0, 60.0, 0.0], sample).unwrap_or_else(|| panic!("a solve"));
    assert!(
        (answer.frame - 150.0).abs() <= 0.08,
        "frame {} is not the rail's midpoint",
        answer.frame
    );
    assert!(
        (answer.distance - 60.0).abs() <= RAIL_GAP_EPSILON,
        "distance {} is not the perpendicular",
        answer.distance
    );
    assert!(!answer.rounds_exhausted, "the loop converged");
    // Each round divides the bracket by nine, so a 200-frame opening bracket
    // reaches 0.08 in four rounds and the 0.4-unit gap test adds one more at
    // this rail's three units per frame.
    assert!(
        (1..=8).contains(&answer.rounds),
        "the refinement took {} rounds",
        answer.rounds
    );
}

#[test]
fn a_closed_rail_brackets_across_its_seam() {
    // A square loop whose last point repeats the first.
    let corners = [
        [0.0, 0.0, 0.0],
        [100.0, 0.0, 0.0],
        [100.0, 0.0, 100.0],
        [0.0, 0.0, 100.0],
        [0.0, 0.0, 0.0],
    ];
    let points = corners
        .iter()
        .enumerate()
        .map(|(slot, position)| RailControlPoint {
            position: *position,
            frame: slot as f32 * 25.0,
        })
        .collect::<Vec<_>>();
    let facts = RailCameraFacts {
        index: 1,
        points: points.clone(),
        target_rest: corners[0],
        camera_rest: [0.0, 50.0, 0.0],
        camera_animated: true,
        target_animated: true,
    };
    assert!(facts.closed(), "the last corner repeats the first");
    // Linear interpolation along the polyline, which is what a linear vector
    // channel of these keys evaluates to.
    let sample = |frame: f32| -> Option<[f32; 3]> {
        let frame = frame.clamp(0.0, 100.0);
        let slot = ((frame / 25.0) as usize).min(3);
        let s = (frame - slot as f32 * 25.0) / 25.0;
        Some(std::array::from_fn(|lane| {
            points[slot].position[lane]
                + s * (points[slot + 1].position[lane] - points[slot].position[lane])
        }))
    };
    // A player just outside the left edge, between corner 3 (frame 75) and the
    // seam at frame 100. The bracket must run 75..100 and not clamp at 0.
    let answer =
        solve_camera(&facts, [-20.0, 0.0, 50.0], sample).unwrap_or_else(|| panic!("a solve"));
    assert!(
        (answer.frame - 87.5).abs() <= 0.5,
        "frame {} did not cross into the last segment",
        answer.frame
    );
    assert!((answer.distance - 20.0).abs() <= 0.5);
}

#[test]
fn rail_transition_releases_after_the_sixtieth_run() {
    let old = PosePair {
        camera: [0.0; 3],
        target: [0.0; 3],
    };
    let new = PosePair {
        camera: [60.0; 3],
        target: [120.0; 3],
    };
    let mut transition =
        RailTransition::start(old, 0.5, 0.75, -1.0).unwrap_or_else(|| panic!("a transition"));
    let mut last = None;
    for run in 0..60 {
        let sample = transition.run(new, 1.0);
        assert_eq!(sample.finished, run == 59);
        last = Some(sample);
    }
    let last = last.unwrap_or_else(|| panic!("sixty samples"));
    assert!(last.pose.camera[0] < new.camera[0]);
    let time_blend = smoothstep_for_test(59.0 / 60.0);
    let expected_fov = 0.5 + (0.75 - 0.5) * smoothstep_for_test(time_blend);
    assert_eq!(last.fov, expected_fov);
    assert!(last.fov < 0.75);
    assert_eq!(transition.elapsed(), 60.0);
}

fn smoothstep_for_test(value: f32) -> f32 {
    value * value * (3.0 - 2.0 * value)
}

#[derive(Clone)]
struct WorldRailAssets {
    table: Arc<RailTable>,
}

impl EventAssets for WorldRailAssets {
    fn sample_map_fog_colour_at_frame(
        &mut self,
        _map: u32,
        _frame: f32,
    ) -> io::Result<Option<[f32; 3]>> {
        // This constructed rail source deliberately has no FogColor controller.
        Ok(None)
    }

    fn camera_rail_table(&mut self, _map: Option<u32>) -> io::Result<Option<Arc<RailTable>>> {
        Ok(Some(Arc::clone(&self.table)))
    }

    fn camera_rail_sample(
        &mut self,
        _map: Option<u32>,
        camera: usize,
        frame: f32,
    ) -> io::Result<Option<PosePair>> {
        let start = camera as f32 * 100.0;
        Ok(Some(PosePair {
            camera: [start + frame, 40.0, 100.0],
            target: [start + frame, 0.0, 0.0],
        }))
    }

    fn camera_scene_object(
        &mut self,
        _map: Option<u32>,
        _selector: u8,
        cut: u32,
        target: bool,
        _frame: f32,
    ) -> io::Result<Option<[f32; 3]>> {
        let start = cut.saturating_sub(1) as f32 * 100.0;
        Ok(Some(if target {
            [start, 0.0, 0.0]
        } else {
            [start, 40.0, 100.0]
        }))
    }
}

#[test]
fn world_rail_switch_blends_and_checkpoint_restore_replays_the_same_phase() -> io::Result<()> {
    let table = RailTable {
        cameras: vec![
            straight(1, [0.0, 0.0, 0.0], [10.0, 0.0, 0.0], 2, 10.0),
            straight(2, [100.0, 0.0, 0.0], [110.0, 0.0, 0.0], 2, 10.0),
        ],
    };
    let mut assets = WorldRailAssets {
        table: Arc::new(table),
    };
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.map.displayed = Some(740);
    let CreateOutcome::Created(jack) = world.actors.create(1, 0, None, 0)? else {
        return Err(io::Error::other("the world refused Jack"));
    };
    let Some(actor) = world.actors.get_mut(jack) else {
        return Err(io::Error::other("Jack disappeared"));
    };
    actor.placement.position = Vector3::new(0.0, 0.0, 0.0);
    world
        .camera_system
        .system
        .move_camera_rail(true, 0.0)
        .unwrap();

    world.run_camera(&mut assets, 1.0)?;
    assert_eq!(world.camera_system.rail_current, Some(0));
    assert!(world.camera_system.rail_transition.is_none());
    let outgoing = world
        .camera_system
        .frame
        .ok_or_else(|| io::Error::other("first rail produced no frame"))?;

    let Some(actor) = world.actors.get_mut(jack) else {
        return Err(io::Error::other("Jack disappeared before the switch"));
    };
    actor.placement.position = Vector3::new(100.0, 0.0, 0.0);
    world.run_camera(&mut assets, 1.0)?;
    assert_eq!(world.camera_system.rail_current, Some(1));
    let switch_start = world
        .camera_system
        .frame
        .ok_or_else(|| io::Error::other("switch produced no frame"))?;
    assert_eq!(switch_start.eye, outgoing.eye);
    assert_eq!(switch_start.target, outgoing.target);
    assert_eq!(
        world
            .camera_system
            .rail_transition
            .as_ref()
            .map(RailTransition::elapsed),
        Some(1.0)
    );

    for _ in 0..14 {
        world.run_camera(&mut assets, 1.0)?;
    }
    let intermediate = world
        .camera_system
        .frame
        .ok_or_else(|| io::Error::other("blend produced no intermediate frame"))?;
    assert!(intermediate.eye[0] > outgoing.eye[0]);
    assert!(intermediate.eye[0] < 100.0);

    let checkpoint = WorldState::capture(&world);
    let mut first_pass = Vec::new();
    for _ in 0..5 {
        world.run_camera(&mut assets, 1.0)?;
        first_pass.push(world.camera_system.frame);
    }
    checkpoint.restore(&mut world)?;
    assert_eq!(
        world
            .camera_system
            .rail_transition
            .as_ref()
            .map(RailTransition::elapsed),
        Some(15.0)
    );
    let mut replay = Vec::new();
    for _ in 0..5 {
        world.run_camera(&mut assets, 1.0)?;
        replay.push(world.camera_system.frame);
    }
    assert_eq!(replay, first_pass);

    for _ in 0..40 {
        world.run_camera(&mut assets, 1.0)?;
    }
    assert!(world.camera_system.rail_transition.is_none());
    let penultimate = world
        .camera_system
        .frame
        .ok_or_else(|| io::Error::other("sixtieth blend run produced no frame"))?;
    assert!(penultimate.eye[0] < 100.0);
    world.run_camera(&mut assets, 1.0)?;
    let direct = world
        .camera_system
        .frame
        .ok_or_else(|| io::Error::other("direct rail run produced no frame"))?;
    assert!(direct.eye[0] >= 100.0);
    assert!(direct.eye[0] > penultimate.eye[0]);
    Ok(())
}

#[test]
fn world_rail_landscape_priority_forces_a_persistent_timed_switch() -> io::Result<()> {
    let table = RailTable {
        cameras: vec![
            straight(1, [0.0, 0.0, 0.0], [10.0, 0.0, 0.0], 2, 10.0),
            straight(2, [100.0, 0.0, 0.0], [110.0, 0.0, 0.0], 2, 10.0),
        ],
    };
    let mut assets = WorldRailAssets {
        table: Arc::new(table),
    };
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.map.displayed = Some(740);
    let CreateOutcome::Created(jack) = world.actors.create(1, 0, None, 0)? else {
        return Err(io::Error::other("the world refused Jack"));
    };
    let actor = world
        .actors
        .get_mut(jack)
        .ok_or_else(|| io::Error::other("Jack disappeared"))?;
    actor.placement.position = Vector3::new(100.0, 0.0, 0.0);
    world
        .camera_system
        .system
        .move_camera_rail(true, 0.0)
        .unwrap();

    world.run_camera(&mut assets, 1.0)?;
    assert_eq!(world.camera_system.rail_current, Some(1));
    assert_eq!(world.camera_system.rail_forced, None);
    let outgoing = world
        .camera_system
        .frame
        .ok_or_else(|| io::Error::other("unrestricted rail produced no frame"))?;

    let actor = world
        .actors
        .get_mut(jack)
        .ok_or_else(|| io::Error::other("Jack disappeared before priority"))?;
    // bytes [1, 0, 5, 0]: force RailCam01 and author five switch frames.
    actor.floor.land_camera = 0x0005_0001;
    world.camera_system.rail_landscape_duration_pending = true;
    world.run_camera(&mut assets, 1.0)?;
    assert_eq!(world.camera_system.rail_forced, Some(0));
    assert_eq!(world.camera_system.rail_current, Some(0));
    assert_eq!(world.camera_system.rail_switch_duration, 5.0);
    let first = world
        .camera_system
        .frame
        .ok_or_else(|| io::Error::other("forced switch produced no frame"))?;
    assert_eq!(first.eye, outgoing.eye);
    assert_eq!(
        world
            .camera_system
            .rail_transition
            .as_ref()
            .map(|transition| (transition.elapsed(), transition.duration())),
        Some((1.0, 5.0))
    );

    let actor = world
        .actors
        .get_mut(jack)
        .ok_or_else(|| io::Error::other("Jack disappeared after priority"))?;
    actor.floor.land_camera = 0;
    world.run_camera(&mut assets, 1.0)?;
    assert_eq!(world.camera_system.rail_forced, Some(0));
    assert_eq!(world.camera_system.rail_current, Some(0));

    let checkpoint = WorldState::capture(&world);
    world.camera_system.rail_forced = None;
    checkpoint.restore(&mut world)?;
    assert_eq!(world.camera_system.rail_forced, Some(0));
    assert_eq!(world.camera_system.rail_switch_duration, 5.0);
    Ok(())
}
