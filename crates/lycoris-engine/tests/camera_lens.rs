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
