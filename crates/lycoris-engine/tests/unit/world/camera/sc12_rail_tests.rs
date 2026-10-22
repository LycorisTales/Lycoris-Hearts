use super::*;
use crate::{
    actors::CreateOutcome,
    camera_rail::{RailCameraFacts, RailTable, RailTransition},
    checkpoint::WorldState,
    interpreter::ScriptHost,
    wait::TriggerRecord,
    world::{EventAssets, PlaybackPolicy, World, WorldHost, camp_camera::CampCameraSnapshot},
};
use lycoris_core::GameBuild;
use std::{io, sync::Arc};

struct RailSource {
    table: Option<Arc<RailTable>>,
    refuse_sample: bool,
    fallback: bool,
    reads: usize,
}
impl RailSource {
    fn ready() -> Self {
        Self {
            table: Some(Arc::new(RailTable {
                cameras: vec![RailCameraFacts {
                    index: 1,
                    points: vec![],
                    target_rest: [10.0, 0.0, 0.0],
                    camera_rest: [10.0, 4.0, 20.0],
                    camera_animated: true,
                    target_animated: true,
                }],
            })),
            refuse_sample: false,
            fallback: false,
            reads: 0,
        }
    }
}
impl EventAssets for RailSource {
    fn sample_map_fog_colour_at_frame(
        &mut self,
        _map: u32,
        _frame: f32,
    ) -> io::Result<Option<[f32; 3]>> {
        // This constructed rail source has no FogColor controller.
        Ok(None)
    }
    fn admit_background_environment(
        &mut self,
        _map: u32,
        _phases: crate::world::background_global::EnvironmentPhases,
        _phase_changes: bool,
    ) -> io::Result<()> {
        // It owns no WLD, ambient, flare or fog controllers; real map394
        // environment admission belongs to the separate SourceAssets case.
        Ok(())
    }
    fn prepared_background_rbad(
        &mut self,
        _map: u32,
    ) -> io::Result<Option<crate::world::background_global::PreparedRbad>> {
        // This isolated lifecycle fixture deliberately has no member1. Real
        // map394 content admission is checked by the SourceAssets cases.
        Ok(Some(crate::world::background_global::PreparedRbad::Absent))
    }
    fn camera_rail_table(&mut self, _map: Option<u32>) -> io::Result<Option<Arc<RailTable>>> {
        self.reads += 1;
        Ok(self.table.clone())
    }
    fn camera_rail_sample(
        &mut self,
        _map: Option<u32>,
        _camera: usize,
        _frame: f32,
    ) -> io::Result<Option<PosePair>> {
        self.reads += 1;
        Ok((!self.refuse_sample).then_some(PosePair {
            camera: [10.0, 4.0, 20.0],
            target: [10.0, 0.0, 0.0],
        }))
    }
    fn camera_rail_pose(&mut self, _map: Option<u32>, _frame: f32) -> io::Result<Option<PosePair>> {
        self.reads += 1;
        Ok(self.fallback.then_some(PosePair {
            camera: [30.0, 4.0, 20.0],
            target: [30.0, 0.0, 0.0],
        }))
    }
    fn camera_scene_object(
        &mut self,
        _map: Option<u32>,
        _selector: u8,
        _cut: u32,
        target: bool,
        _frame: f32,
    ) -> io::Result<Option<[f32; 3]>> {
        Ok(Some(if target {
            [10.0, 0.0, 0.0]
        } else {
            [10.0, 4.0, 20.0]
        }))
    }
}

fn world(with_actor: bool) -> io::Result<World> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.map.displayed = Some(394);
    if with_actor {
        assert!(matches!(
            world.actors.create(1, 0, None, 0)?,
            CreateOutcome::Created(_)
        ));
    }
    world
        .camera_system
        .system
        .set_camera_position([0.0, 4.0, 20.0]);
    world
        .camera_system
        .system
        .set_target_position([0.0, 0.0, 0.0]);
    arm(&mut world, 60.0)?;
    Ok(world)
}
fn arm(world: &mut World, duration: f32) -> io::Result<()> {
    world
        .camera_system
        .system
        .move_camera_rail(true, duration)?;
    world.camera_system.rail_current = None;
    world.camera_system.rail_solve = None;
    world.camera_system.rail_transition = None;
    world.camera_system.rail_duration = duration;
    world.camera_system.rail_switch_duration = -1.0;
    Ok(())
}
fn wait(world: &mut World, flags: u16) -> Option<bool> {
    let mut source = RailSource::ready();
    WorldHost {
        world,
        assets: &mut source,
    }
    .check_trigger(TriggerRecord {
        kind: 5,
        flags,
        ..TriggerRecord::default()
    })
}
fn phases(
    world: &mut World,
) -> (
    Option<CameraFrame>,
    Option<(u32, u32)>,
    bool,
    Option<bool>,
    String,
) {
    let transition = world
        .camera_system
        .rail_transition
        .as_ref()
        .map(|t| (t.elapsed().to_bits(), t.duration().to_bits()));
    (
        world.camera_system.frame,
        transition,
        world.camera_system.system.rail_busy(),
        wait(world, 1),
        world.seeded_digest("sc12-fixture".into()),
    )
}

#[test]
fn sc12_selection_clears_busy_before_positive_or_default_interpolation_and_restores()
-> io::Result<()> {
    for duration in [60.0, -1.0] {
        let mut world = world(true)?;
        arm(&mut world, duration)?;
        assert_eq!(wait(&mut world, 1), Some(true));
        let before = WorldState::capture(&world);
        let before_digest = world.seeded_digest("sc12-fixture".into());
        let mut source = RailSource::ready();
        let mut expected = Vec::new();
        for _ in 0..6 {
            world.run_camera(&mut source, 1.0)?;
            assert!(!world.camera_system.system.rail_busy());
            assert!(world.camera_system.rail_transition.is_some());
            assert_eq!(wait(&mut world, 1), Some(false));
            expected.push(phases(&mut world));
        }
        before.restore(&mut world)?;
        assert_eq!(world.seeded_digest("sc12-fixture".into()), before_digest);
        assert!(world.camera_system.system.rail_busy());
        for row in expected {
            world.run_camera(&mut source, 1.0)?;
            assert_eq!(phases(&mut world), row);
        }
        let during = WorldState::capture(&world);
        let mut later = Vec::new();
        for _ in 0..6 {
            world.run_camera(&mut source, 1.0)?;
            later.push(phases(&mut world));
        }
        during.restore(&mut world)?;
        for row in later {
            world.run_camera(&mut source, 1.0)?;
            assert_eq!(phases(&mut world), row);
        }
    }
    Ok(())
}

#[test]
fn sc12_halt_defers_selection_and_an_existing_transition_without_progress() -> io::Result<()> {
    let mut world = world(true)?;
    world.camera_system.rail_frame = 23.0;
    world.camera_system.system.set_suspended(true);
    let saved = WorldState::capture(&world);
    let mut source = RailSource::ready();
    for _ in 0..4 {
        world.run_camera(&mut source, 1.0)?;
    }
    assert_eq!(
        source.reads, 0,
        "halt precedes rail provider/selection work"
    );
    assert_eq!(world.camera_system.rail_frame, 23.0);
    assert!(world.camera_system.system.rail_busy());
    assert!(world.camera_system.rail_transition.is_none());
    world.camera_system.system.set_suspended(false);
    world.run_camera(&mut source, 1.0)?;
    let expected = phases(&mut world);
    saved.restore(&mut world)?;
    world.camera_system.system.set_suspended(false);
    world.run_camera(&mut source, 1.0)?;
    assert_eq!(phases(&mut world), expected);
    world.camera_system.system.set_suspended(true);
    let elapsed = world.camera_system.rail_transition.unwrap().elapsed();
    let frame = world.camera_system.rail_frame;
    for _ in 0..4 {
        world.run_camera(&mut source, 1.0)?;
    }
    assert_eq!(
        world.camera_system.rail_transition.unwrap().elapsed(),
        elapsed
    );
    assert_eq!(world.camera_system.rail_frame, frame);
    assert!(!world.camera_system.system.rail_busy());
    Ok(())
}

#[test]
fn sc12_camp_restores_busy_owner_and_digests_exact_transition_bits() -> io::Result<()> {
    let mut world = world(true)?;
    let before = world.camera_system.clone();
    let parked = CampCameraSnapshot::push(&mut world.camera_system)?;
    assert!(!world.camera_system.system.rail_busy());
    assert!(parked.saved().system.rail_busy());
    parked.pop(&mut world.camera_system);
    assert_eq!(world.camera_system, before);
    let digest = world.seeded_digest("sc12-fixture".into());
    world.camera_system.system.release_rail_interpolator();
    assert_ne!(world.seeded_digest("sc12-fixture".into()), digest);
    let pose = PosePair {
        camera: [0.0, 4.0, 20.0],
        target: [0.0, 0.0, 0.0],
    };
    world.camera_system.rail_transition = RailTransition::start(pose, 0.5, 0.75, 60.0);
    let positive = world.seeded_digest("sc12-fixture".into());
    let signed = PosePair {
        camera: [-0.0, 4.0, 20.0],
        ..pose
    };
    world.camera_system.rail_transition = RailTransition::start(signed, 0.5, 0.75, 60.0);
    assert_ne!(world.seeded_digest("sc12-fixture".into()), positive);
    Ok(())
}
