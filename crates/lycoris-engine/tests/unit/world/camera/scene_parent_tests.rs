use super::{
    CameraOutcome, CameraScene, CameraSceneSource, DEFAULT_SCREEN, SceneCameraName, SessionCamera,
};
use crate::{
    camera_runtime::{CameraRequest, SceneObject, TickInput},
    commands::{DecodedCommand, request::RequestOrigin},
    world::{EventAssets, PlaybackPolicy, World},
};
use lycoris_core::GameBuild;

#[derive(Default)]
struct Source;

impl CameraSceneSource for Source {
    fn object(&mut self, _: SceneCameraName) -> Option<[f32; 3]> {
        None
    }
    fn local_object(&mut self, name: SceneCameraName) -> Option<SceneObject> {
        (name.target && (name.cut == 1 || name.cut == 2)).then_some(SceneObject {
            position: [100.0 * name.cut as f32, -100.0, 0.0],
            ..SceneObject::default()
        })
    }
    fn lens(&mut self, _: SceneCameraName) -> Option<crate::camera_runtime::AuthoredLens> {
        None
    }
}

fn apply(session: &mut SessionCamera, request: CameraRequest) {
    let mut source = Source;
    let mut scene = CameraScene {
        source: &mut source,
        screen: DEFAULT_SCREEN,
    };
    assert!(matches!(
        session.apply(request, &mut scene, false),
        CameraOutcome::Applied
    ));
}

#[test]
fn named_parent_identity_survives_retargeting_and_reselection_of_the_original_object() {
    let mut camera = SessionCamera::default();
    apply(
        &mut camera,
        CameraRequest::SetCameraTarget {
            selector: 0,
            cut: 1,
        },
    );
    camera.system.set_camera_position([10.0, -20.0, 30.0]);
    apply(&mut camera, CameraRequest::BindCameraTarget(true));
    camera.system.set_target_position([150.0, -100.0, 0.0]);
    apply(
        &mut camera,
        CameraRequest::SetCameraTarget {
            selector: 0,
            cut: 2,
        },
    );
    assert_eq!(
        camera.system.frame(&TickInput::default()).unwrap().eye,
        [160.0, -120.0, 30.0]
    );
    assert_eq!(camera.parent_target.unwrap().cut, 1);
    apply(
        &mut camera,
        CameraRequest::SetCameraTarget {
            selector: 0,
            cut: 1,
        },
    );
    assert!(camera.system.camera_parent_follows_target());
    camera.system.set_target_position([250.0, -100.0, 0.0]);
    assert_eq!(
        camera.system.frame(&TickInput::default()).unwrap().eye,
        [260.0, -120.0, 30.0]
    );
    camera.set_scene_map(Some(241));
    assert!(!camera.system.camera_has_parent());
}

#[test]
fn strict_world_command51_parents_and_detaches_the_published_camera_frame() -> std::io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world
        .camera_system
        .system
        .set_camera_position([-3.0, -203.0, 333.0]);
    world
        .camera_system
        .system
        .set_target_position([100.0, -100.0, 50.0]);
    let origin = RequestOrigin {
        tick: 1,
        slot: 0,
        mode: 1,
        script: 1,
    };
    struct NoScene;
    impl EventAssets for NoScene {}
    for (mode, eye) in [(14, [97.0, -303.0, 383.0]), (15, [-3.0, -203.0, 333.0])] {
        world.camera_command(
            &mut NoScene,
            origin,
            &DecodedCommand {
                offset: 0,
                header: 0,
                opcode: 0x51,
                argument: mode,
                keep_going: false,
                operand_count: 0,
                operands: Vec::new(),
            },
        )?;
        world.run_camera(&mut NoScene, 1.0)?;
        let frame = world.camera_system.frame.unwrap();
        assert_eq!(frame.eye, eye);
        assert_eq!(
            [frame.world[0][3], frame.world[1][3], frame.world[2][3]],
            eye
        );
        assert_eq!(world.camera.position.as_array(), eye);
        assert_eq!(world.camera.target.as_array(), [100.0, -100.0, 50.0]);
        assert!(
            !world
                .diagnostics
                .iter()
                .any(|row| row.message.contains("CB07"))
        );
    }
    Ok(())
}

#[test]
fn character_capture_resolves_current_parent_world_and_rejects_a_missing_model()
-> std::io::Result<()> {
    use crate::{
        actors::CreateOutcome,
        placement::{AttachedTransform, Attachment, Placement, Posture, Vector3},
    };
    struct NoScene;
    impl EventAssets for NoScene {}
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(parent) = world.actors.create(1, 0, None, 0)? else {
        unreachable!()
    };
    let CreateOutcome::Created(child) = world.actors.create(2, 0, None, 0)? else {
        unreachable!()
    };
    let entry = world.actors.get_mut(parent).unwrap();
    entry.data_attached = true;
    entry.placement = Placement {
        position: Vector3::new(100.0, 0.0, 200.0),
        posture: Posture {
            yaw: std::f32::consts::FRAC_PI_2,
            ..Posture::default()
        },
    };
    let entry = world.actors.get_mut(child).unwrap();
    entry.data_attached = true;
    entry.placement.position = Vector3::new(999.0, 999.0, 999.0);
    entry.attachment = Some(Attachment::CharacterBone {
        parent,
        bone: [0; 16],
        transform: AttachedTransform {
            local: Placement {
                position: Vector3::new(0.0, 0.0, 10.0),
                ..Placement::default()
            },
            ..AttachedTransform::default()
        },
    });
    world.camera_system.capture_character = Some((2, 0));
    let system = &mut world.camera_system.system;
    system.arm_capture(3.0);
    system.set_capture_offset([0.0, -100.0, 0.0], true);
    system.set_capture_posture([0.0; 3], false);
    system.set_camera_target_coefficient(1.0, 0.0);
    system.set_camera_position([-3.0, -203.0, 333.0]);
    system.bind_camera_target(true)?;
    world.run_camera(&mut NoScene, 1.0)?;
    for (actual, expected) in world
        .camera_system
        .frame
        .unwrap()
        .eye
        .into_iter()
        .zip([443.0, -303.0, 203.0])
    {
        assert!((actual - expected).abs() < 0.001, "{actual} != {expected}");
    }
    let target = world.camera_system.system.target();
    let resolved = world.camera_system.stats.capture_resolutions;
    world.actors.get_mut(child).unwrap().data_attached = false;
    world.actors.get_mut(parent).unwrap().placement.position.x = -500.0;
    world.run_camera(&mut NoScene, 1.0)?;
    assert_eq!(world.camera_system.stats.capture_resolutions, resolved);
    assert_eq!(world.camera_system.system.target(), target);
    Ok(())
}
