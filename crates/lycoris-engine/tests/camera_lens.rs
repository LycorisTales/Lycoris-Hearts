use crate::common;

use lycoris_engine::camera_runtime::{
    self as camera, AuthoredLens, CameraRequest, DEFAULT_CAMERA_ANGLE, MoveFlags, MoveKind,
    MoveRecord, TickInput,
};
use lycoris_engine::commands::DecodedCommand;
use lycoris_engine::world::camera::{
    CameraScene, CameraSceneSource, DEFAULT_SCREEN, SceneCameraName, SessionCamera,
};
use std::io;

/// Map 6's authored `RMAC` angle, both `AnimCam01` and `RailCam01`.
const MAP6_ANGLE_BITS: u32 = 0x3f15_39d3;

use common::decoded_command as command;

fn select_camera(camera_cut: u16, target_cut: u16, argument: u8) -> DecodedCommand {
    command(
        0x50,
        argument,
        &[u32::from(camera_cut) | (u32::from(target_cut) << 16)],
    )
}

fn requests(command: &DecodedCommand) -> io::Result<Vec<CameraRequest>> {
    let mut diagnostics = Vec::new();
    camera::decode_camera_command(command, &mut diagnostics)
}

/// A provider that answers one authored lens for one `(selector, cut)` and
/// nothing else — the shape `EventAssets::camera_scene_lens` has.
struct OneCamera {
    selector: u8,
    cut: u32,
    lens: AuthoredLens,
    asked: Vec<SceneCameraName>,
}

impl CameraSceneSource for OneCamera {
    fn object(&mut self, _: SceneCameraName) -> Option<[f32; 3]> {
        None
    }
    fn lens(&mut self, name: SceneCameraName) -> Option<AuthoredLens> {
        self.asked.push(name);
        (name.selector == self.selector && name.cut == self.cut && !name.target)
            .then_some(self.lens)
    }
}

fn map6_lens() -> AuthoredLens {
    AuthoredLens {
        angle_260: f32::from_bits(MAP6_ANGLE_BITS),
        field_274: 0.5,
        use_offsets: 0,
        offset_298: 0.0,
        offset_2a8: 0.0,
    }
}

fn apply(
    session: &mut SessionCamera,
    source: &mut dyn CameraSceneSource,
    command: &DecodedCommand,
) {
    let mut scene = CameraScene {
        source,
        screen: DEFAULT_SCREEN,
    };
    for request in requests(command).unwrap_or_default() {
        let _ = session.apply(request, &mut scene, false);
    }
}

/// Mid-cutscene `zoom_base` is 0.8 (`camera-runtime.md` §2), which is what the
/// `500_13 Fade in` savestate carries in `+0x254` and `+0x258`.
fn posed_session() -> SessionCamera {
    let mut session = SessionCamera::default();
    session.system.set_camera_position([0.0, 0.0, 0.0]);
    session.system.set_target_position([0.0, 0.0, 100.0]);
    session
}

/// The defect this file closes: without a bound lens the published `+0x260` is
/// `SetDefaultCameraPara`'s 40 degrees and `+0x278` is 506.415.
#[test]
fn an_unresolved_camera_keeps_set_default_camera_paras_lens() -> io::Result<()> {
    let mut session = posed_session();

    let mut map6 = OneCamera {
        selector: 0,
        cut: 1,
        lens: map6_lens(),
        asked: Vec::new(),
    };
    apply(&mut session, &mut map6, &select_camera(1, 0xffff, 0));
    if session.system.lens().angle_260.to_bits() != MAP6_ANGLE_BITS {
        return Err(io::Error::other("the setup did not select map 6's lens"));
    }
    let mut source = OneCamera {
        selector: 9,
        cut: 9,
        lens: map6_lens(),
        asked: Vec::new(),
    };
    apply(&mut session, &mut source, &select_camera(1, 0xffff, 0));
    if session.stats.lens_bound != 1 || session.stats.lens_unbound != 1 {
        return Err(io::Error::other(
            "an unanswered lookup must not bind a lens",
        ));
    }
    let frame = session
        .system
        .run(&TickInput::default())
        .map_err(io::Error::other)?;
    if frame.angle_260.to_bits() != DEFAULT_CAMERA_ANGLE.to_bits() {
        return Err(io::Error::other(format!(
            "expected the SetDefaultCameraPara fallback, got {:#010x}",
            frame.angle_260.to_bits()
        )));
    }
    Ok(())
}

/// The fix: a resolved `AnimCam01` publishes the archive's `+0x260`, and the
/// `+0x278`/`+0x298` the console's `6 - 500_13 Fade in` savestate carries.
#[test]
fn select_camera_publishes_the_archives_authored_angle() -> io::Result<()> {
    let mut session = posed_session();

    session.system.move_camera_etc(
        MoveKind::ZoomBase,
        MoveFlags(0),
        &[MoveRecord::scalar(0.8, 0)],
    );
    let mut source = OneCamera {
        selector: 0,
        cut: 1,
        lens: map6_lens(),
        asked: Vec::new(),
    };
    apply(&mut session, &mut source, &select_camera(1, 0xffff, 0));
    if session.stats.lens_bound != 1 {
        return Err(io::Error::other("the authored lens was not bound"));
    }
    let bound = session
        .bound_lens
        .ok_or_else(|| io::Error::other("no bound lens recorded"))?;
    if (bound.name.selector, bound.name.cut) != (0, 1) {
        return Err(io::Error::other("GetCameraObject named the wrong camera"));
    }

    session.system.move_camera_etc(
        MoveKind::Scale254,
        MoveFlags(0),
        &[MoveRecord::scalar(0.8, 0)],
    );
    let frame = session
        .system
        .run(&TickInput::default())
        .map_err(io::Error::other)?;
    if frame.angle_260.to_bits() != MAP6_ANGLE_BITS {
        return Err(io::Error::other(format!(
            "published +0x260 is {:#010x}, not the archive's {MAP6_ANGLE_BITS:#010x}",
            frame.angle_260.to_bits()
        )));
    }
    // `tan(0.5829135775566101 / 2)` is 0.3, so
    // `sx = 288 / 0.3 * 0.8 * 0.8 = 614.4` and `near = sx / 16 = 38.4`
    // (`+0x3DD` is set because `use_offsets` is 0). The port's `tanf` is one ULP
    // below the console's, which `camera-runtime.md` §5 already bounds at 1e-6
    // relative; assert against that bound rather than the exact word.
    let relative = |value: f32, reference: f32| ((value - reference) / reference).abs();

    if relative(frame.scale_x, f32::from_bits(0x4419_999a)) > 1e-6 {
        return Err(io::Error::other(format!(
            "+0x278 is {}, not the console's 614.4000244140625",
            frame.scale_x
        )));
    }

    if relative(frame.near_z, f32::from_bits(0x4219_999a)) > 1e-6 {
        return Err(io::Error::other(format!(
            "+0x298 is {}, not the console's 38.400002",
            frame.near_z
        )));
    }
    if frame.field_274 != 0.5 || frame.flag_3dd != 1 {
        return Err(io::Error::other("use_offsets 0 must leave +0x3DD set"));
    }
    Ok(())
}

#[test]
fn reselecting_live_camera_preserves_script_pose_until_scene_replacement() {
    struct Source;
    impl CameraSceneSource for Source {
        fn object(&mut self, name: SceneCameraName) -> Option<[f32; 3]> {
            Some(if name.target {
                [778.0, -132.0, -2299.0]
            } else {
                [1502.0, -343.0, -2963.0]
            })
        }
        fn lens(&mut self, name: SceneCameraName) -> Option<AuthoredLens> {
            (!name.target).then_some(map6_lens())
        }
    }
    let mut session = SessionCamera::default();
    let mut source = Source;
    session.set_scene_map(Some(174));
    apply(&mut session, &mut source, &select_camera(1, 1, 0));
    let eye = [-1734.0, -109.0, -3104.0];
    let target = [-1854.0, -127.0, -3188.0];
    session.system.set_camera_position(eye);
    session.system.set_target_position(target);
    session.system.lens_mut().angle_260 = 0.7;
    apply(&mut session, &mut source, &select_camera(1, 1, 0));
    assert_eq!(session.system.camera().position, eye);
    assert_eq!(session.system.target().position, target);
    assert_eq!(session.system.lens().angle_260, 0.7);
    session.reset_scene_objects();
    apply(&mut session, &mut source, &select_camera(1, 1, 0));
    assert_eq!(session.system.camera().position, [1502.0, -343.0, -2963.0]);
    assert_eq!(session.system.lens().angle_260.to_bits(), MAP6_ANGLE_BITS);
    session.system.set_camera_position(eye);
    session.set_scene_map(Some(288));
    apply(&mut session, &mut source, &select_camera(1, 1, 0));
    assert_eq!(session.system.camera().position, [1502.0, -343.0, -2963.0]);
}

/// SelectCamera cut 0 and DetachData's SelectCamera(0, 0) make +0x100 active
/// again with the object and lens a scene camera left it (USA 27A8F8,
/// 275440); selecting it again keeps that lens.
#[test]
fn cut_zero_returns_the_systems_own_camera_and_lens() {
    struct Node;
    impl CameraSceneSource for Node {
        fn object(&mut self, name: SceneCameraName) -> Option<[f32; 3]> {
            (name.cut == 1 && !name.target).then_some([500.0, 0.0, 0.0])
        }
        fn lens(&mut self, name: SceneCameraName) -> Option<AuthoredLens> {
            (name.cut == 1 && !name.target).then_some(map6_lens())
        }
    }
    let mut session = posed_session();
    let mut node = Node;
    session.system.set_camera_position([10.0, 20.0, 30.0]);
    session.system.lens_mut().angle_260 = 0.7;
    apply(&mut session, &mut node, &select_camera(1, 0xffff, 0));
    assert_eq!(session.system.lens().angle_260.to_bits(), MAP6_ANGLE_BITS);
    apply(&mut session, &mut node, &select_camera(0, 0xffff, 0));
    assert_eq!(session.system.camera().position, [10.0, 20.0, 30.0]);
    assert_eq!(session.system.lens().angle_260, 0.7);
    apply(&mut session, &mut node, &select_camera(0, 0xffff, 0));
    assert_eq!(session.system.lens().angle_260, 0.7);
    apply(&mut session, &mut node, &select_camera(1, 0xffff, 0));
    session.reset_scene_objects();
    assert_eq!(session.system.camera().position, [10.0, 20.0, 30.0]);
    assert_eq!(session.system.lens().angle_260, 0.7);
}

/// Command_54 source 0 cut 0 moves from GetCameraObject's own +0x100 (USA
/// 27A8F8), which keeps its state while a scene camera holds +0x10; offset
/// mode 2 dots the offset's unwritten +0xAC with the matrix translation.
#[test]
fn a_cut_zero_move_source_is_the_systems_own_camera() {
    struct Node;
    impl CameraSceneSource for Node {
        fn object(&mut self, name: SceneCameraName) -> Option<[f32; 3]> {
            (name.cut == 1 && !name.target).then_some([500.0, 0.0, 0.0])
        }
        fn lens(&mut self, _: SceneCameraName) -> Option<AuthoredLens> {
            None
        }
    }
    let mut session = posed_session();
    let mut node = Node;
    session.system.set_camera_position([10.0, 20.0, 30.0]);
    apply(&mut session, &mut node, &select_camera(1, 0xffff, 0));
    assert_eq!(session.system.camera().position, [500.0, 0.0, 0.0]);
    let offset = [0.0f32, 1.0, 0.0, 0.0].map(f32::to_bits);
    let own = command(0x54, 0x04, &[offset[0], offset[1], offset[2], offset[3], 0]);
    apply(&mut session, &mut node, &own);
    assert_eq!(session.system.camera().position, [11.0, 20.0, 30.0]);
    let rotated = command(0x54, 0x08, &[offset[0], offset[1], offset[2], offset[3], 0]);
    let mut scene = CameraScene {
        source: &mut node,
        screen: DEFAULT_SCREEN,
    };
    for request in requests(&rotated).unwrap() {
        assert!(matches!(
            session.apply(request, &mut scene, false),
            lycoris_engine::world::camera::CameraOutcome::Unowned(_)
        ));
    }
}

/// A scene camera selected again is the node it was left as: SelectCamera
/// 27A1AC..27A1E8 only clears the outgoing node's pivot and parent, and
/// GetCameraObject 27A850 finds the same object by name later.
#[test]
fn a_reselected_scene_camera_keeps_what_was_done_to_it() {
    struct Nodes;
    impl CameraSceneSource for Nodes {
        fn object(&mut self, name: SceneCameraName) -> Option<[f32; 3]> {
            (!name.target && matches!(name.cut, 1 | 2)).then_some([
                100.0 * name.cut as f32,
                0.0,
                0.0,
            ])
        }
        fn lens(&mut self, name: SceneCameraName) -> Option<AuthoredLens> {
            (!name.target && matches!(name.cut, 1 | 2)).then_some(map6_lens())
        }
    }
    let mut session = posed_session();
    let mut nodes = Nodes;
    apply(&mut session, &mut nodes, &select_camera(1, 0xffff, 0));
    session.system.set_camera_position([7.0, 8.0, 9.0]);
    session.system.lens_mut().angle_260 = 0.7;
    apply(&mut session, &mut nodes, &select_camera(2, 0xffff, 0));
    assert_eq!(session.system.camera().position, [200.0, 0.0, 0.0]);
    assert_eq!(session.system.lens().angle_260.to_bits(), MAP6_ANGLE_BITS);
    apply(&mut session, &mut nodes, &select_camera(1, 0xffff, 0));
    assert_eq!(session.system.camera().position, [7.0, 8.0, 9.0]);
    assert_eq!(session.system.lens().angle_260, 0.7);
    session.reset_scene_objects();
    apply(&mut session, &mut nodes, &select_camera(1, 0xffff, 0));
    assert_eq!(session.system.camera().position, [100.0, 0.0, 0.0]);
}

/// SelectCamera never writes the incoming camera's CTargetObject +0x210
/// (USA 27A180): a camera selected again without SetCameraTarget looks at
/// the target it was left with, until SetCameraTarget (27A0F8) points it
/// at +0x14 again.
#[test]
fn a_camera_selected_without_a_target_looks_at_its_own() -> io::Result<()> {
    struct Pairs;
    impl CameraSceneSource for Pairs {
        fn object(&mut self, name: SceneCameraName) -> Option<[f32; 3]> {
            let cut = name.cut as f32;
            match (name.cut, name.target) {
                (1 | 2, false) => Some([10.0 * cut, 0.0, 0.0]),
                (1 | 2, true) => Some([0.0, 0.0, 400.0 * cut]),
                _ => None,
            }
        }
        fn lens(&mut self, _: SceneCameraName) -> Option<AuthoredLens> {
            None
        }
    }
    fn look(session: &mut SessionCamera) -> io::Result<[f32; 3]> {
        let frame = session
            .system
            .run(&TickInput::default())
            .map_err(io::Error::other)?;
        Ok(frame.target)
    }
    let mut session = SessionCamera::default();
    let mut pairs = Pairs;
    apply(&mut session, &mut pairs, &select_camera(1, 1, 0));
    assert_eq!(look(&mut session)?, [0.0, 0.0, 400.0]);
    apply(&mut session, &mut pairs, &select_camera(2, 2, 0));
    assert_eq!(look(&mut session)?, [0.0, 0.0, 800.0]);
    apply(&mut session, &mut pairs, &select_camera(1, 0xffff, 0));
    assert_eq!(look(&mut session)?, [0.0, 0.0, 400.0]);
    assert_eq!(session.system.target().position, [0.0, 0.0, 800.0]);
    apply(&mut session, &mut pairs, &select_camera(0xffff, 2, 0));
    assert_eq!(look(&mut session)?, [0.0, 0.0, 800.0]);
    Ok(())
}

/// CCamera's constructor leaves +0x210 at 0 (1B5364) and InitBgCamera never
/// sets +0x100's, so the first view is the camera's own posture; a first
/// SelectCamera keeps the record's own target node (CreateTree 23BD08..
/// 23BD10), or 0 for a record without one, until SetCameraTarget.
#[test]
fn a_first_selection_looks_at_the_records_own_target() -> io::Result<()> {
    use lycoris_engine::world::camera::AuthoredLook;
    struct Records;
    impl CameraSceneSource for Records {
        fn object(&mut self, name: SceneCameraName) -> Option<[f32; 3]> {
            (!name.target && matches!(name.cut, 1 | 2)).then_some([0.0, 0.0, 0.0])
        }
        fn lens(&mut self, _: SceneCameraName) -> Option<AuthoredLens> {
            None
        }
        fn authored_look(&mut self, camera: SceneCameraName) -> Option<AuthoredLook> {
            Some(match camera.cut {
                1 => AuthoredLook::Node {
                    name: None,
                    object: camera::SceneObject {
                        position: [0.0, 300.0, 300.0],
                        ..Default::default()
                    },
                },
                _ => AuthoredLook::Zero,
            })
        }
    }
    fn look(session: &mut SessionCamera) -> io::Result<[f32; 3]> {
        let frame = session
            .system
            .run(&TickInput::default())
            .map_err(io::Error::other)?;
        Ok(frame.target)
    }
    let mut session = SessionCamera::default();
    session.system.set_camera_position([0.0, 0.0, 0.0]);
    session.system.set_target_position([500.0, 0.0, 0.0]);
    assert_eq!(look(&mut session)?, [0.0, 0.0, 1.0]);
    let mut records = Records;
    apply(&mut session, &mut records, &select_camera(1, 0xffff, 0));
    assert_eq!(look(&mut session)?, [0.0, 300.0, 300.0]);
    apply(&mut session, &mut records, &select_camera(2, 0xffff, 0));
    assert_eq!(look(&mut session)?, [0.0, 0.0, 1.0]);
    apply(&mut session, &mut records, &select_camera(0xffff, 1, 0));
    assert_eq!(look(&mut session)?, [500.0, 0.0, 0.0]);
    Ok(())
}
