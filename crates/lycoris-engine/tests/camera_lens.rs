use crate::common;

use lycoris_engine::camera_runtime::{
    self as camera, AuthoredLens, CameraLens, CameraRequest, DEFAULT_CAMERA_ANGLE, MoveFlags,
    MoveKind, MoveRecord, TickInput,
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
fn cut_zero_asks_for_no_scene_camera() -> io::Result<()> {
    let mut session = posed_session();
    let mut source = OneCamera {
        selector: 0,
        cut: 0,
        lens: map6_lens(),
        asked: Vec::new(),
    };
    // Camera cut 0 with a target cut, so the command still decodes two requests.
    apply(&mut session, &mut source, &select_camera(0, 0xffff, 0));
    if !source.asked.is_empty() {
        return Err(io::Error::other(
            "cut 0 must not name a scene camera at all",
        ));
    }
    if session.system.lens().angle_260.to_bits() != DEFAULT_CAMERA_ANGLE.to_bits() {
        return Err(io::Error::other("cut 0 must keep the default camera"));
    }
    Ok(())
}

/// The pointer swap, not a field patch: each selection starts from
/// `SetDefaultCameraPara`'s basis, so a camera whose record clears
/// `use_offsets` restores `+0x3DD` even when the camera selected before it set
/// an authored near.
#[test]
fn each_selection_starts_from_the_create_tree_basis() -> io::Result<()> {
    let mut session = posed_session();
    let authored_near = AuthoredLens {
        angle_260: f32::from_bits(MAP6_ANGLE_BITS),
        field_274: 0.25,
        use_offsets: 1,
        offset_298: 12.5,
        offset_2a8: 4000.0,
    };
    let mut first = OneCamera {
        selector: 0,
        cut: 1,
        lens: authored_near,
        asked: Vec::new(),
    };
    apply(&mut session, &mut first, &select_camera(1, 0xffff, 0));
    let lens = *session.system.lens();
    if lens.flag_3dd != 0 || lens.viewport_290[2] != 12.5 || lens.viewport_2a0[2] != 4000.0 {
        return Err(io::Error::other(
            "use_offsets 1 must clear +0x3DD and install the authored near/far",
        ));
    }
    if lens.field_274 != 0.25 {
        return Err(io::Error::other("+0x274 must come from the record"));
    }
    let mut second = OneCamera {
        selector: 1,
        cut: 2,
        lens: map6_lens(),
        asked: Vec::new(),
    };
    apply(&mut session, &mut second, &select_camera(2, 0xffff, 1));
    let lens = *session.system.lens();
    if lens.flag_3dd != 1 {
        return Err(io::Error::other(
            "a record with use_offsets 0 must leave the basis +0x3DD set",
        ));
    }
    if lens.viewport_290[2] != CameraLens::background_defaults(576, 416).viewport_290[2] {
        return Err(io::Error::other(
            "the basis near must be SetDefaultCameraPara's",
        ));
    }
    Ok(())
}

#[test]
fn the_target_table_binds_no_lens() -> io::Result<()> {
    let mut session = posed_session();
    let mut source = OneCamera {
        selector: 0,
        cut: 1,
        lens: map6_lens(),
        asked: Vec::new(),
    };
    // Camera cut absent (`0xFFFF`), target cut 1.
    apply(&mut session, &mut source, &select_camera(0xffff, 1, 0));
    if session.stats.lens_bound != 0 {
        return Err(io::Error::other("a target selection bound a lens"));
    }
    if session.system.lens().angle_260.to_bits() != DEFAULT_CAMERA_ANGLE.to_bits() {
        return Err(io::Error::other("a target selection changed the lens"));
    }
    Ok(())
}

#[test]
fn the_eleven_savestate_angles_are_authored_or_the_fallback() -> io::Result<()> {
    // Reference pairs of camera state and live +0x260 bits.
    let states: [(&str, u32); 11] = [
        ("1 - Map6", 0x3f15_39d3),
        ("2 - Nuevo NPC", 0x3f49_0fdb),
        ("3 - Jacks Place", 0x3f15_39d3),
        ("4 - Map312", 0x3f30_eca9),
        ("5 - 500_13 Mid Scene", 0x3f15_39d3),
        ("6 - 500_13 Fade in", 0x3f15_39d3),
        ("7 - 16x9 Map312", 0x3f30_eca9),
        ("8 - Nuevo Night", 0x3f49_0fdb),
        ("9 - Title Card Battle", 0x3f21_f041),
        ("Extra - Jack Debug Char Viewer", 0x3f32_b8c2),
        ("Extra - Title Card Debug Char Viewer", 0x3f32_b8c2),
    ];
    for (state, bits) in states {
        let mut session = SessionCamera::default();
        session.system.set_camera_position([0.0, 0.0, 0.0]);
        session.system.set_target_position([0.0, 0.0, 100.0]);
        if bits == DEFAULT_CAMERA_ANGLE.to_bits() {
            // No selection at all: the fallback camera is already installed.
            if session.system.lens().angle_260.to_bits() != bits {
                return Err(io::Error::other(format!("{state}: fallback mismatch")));
            }
            continue;
        }
        let mut source = OneCamera {
            selector: 1,
            cut: 1,
            lens: AuthoredLens {
                angle_260: f32::from_bits(bits),
                field_274: 0.5,
                use_offsets: 0,
                offset_298: 0.0,
                offset_2a8: 0.0,
            },
            asked: Vec::new(),
        };

        apply(&mut session, &mut source, &select_camera(1, 0xffff, 1));
        let frame = session
            .system
            .run(&TickInput::default())
            .map_err(io::Error::other)?;
        if frame.angle_260.to_bits() != bits {
            return Err(io::Error::other(format!(
                "{state}: published {:#010x}, console {bits:#010x}",
                frame.angle_260.to_bits()
            )));
        }
    }
    Ok(())
}

/// The archive half, against the source: map 6's two `RMAC` cameras carry the
/// console's live word, and map 312's, map 1's and map 490's carry theirs.
/// Skips without `LYCORIS_GAME_PATH`; no game bytes enter the repository.
#[test]
fn the_map_archives_carry_the_console_angles() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let path = std::path::PathBuf::from(path);
    if !path.exists() {
        println!("skipped: LYCORIS_GAME_PATH does not exist");
        return Ok(());
    }
    // `(map, camera name, the live +0x260 of the savestate on that map)`.
    let cases: [(u32, &[u8], u32); 5] = [
        (6, b"AnimCam01", 0x3f15_39d3),
        (6, b"RailCam01", 0x3f15_39d3),
        (1, b"RailCam01", 0x3f49_0fdb),
        (312, b"RailCam01", 0x3f30_eca9),
        (490, b"BttlCam01", 0x3f21_f041),
    ];
    let source =
        lycoris_formats::source::open_source(&path, lycoris_formats::source::DEFAULT_READ_LIMIT)?;
    let limit = lycoris_formats::source::DEFAULT_READ_LIMIT as usize;
    for (map, name, bits) in cases {
        let archive =
            lycoris_assets::map_archive::PreparedMapArchive::load(source.as_ref(), map, limit)?
                .ok_or_else(|| io::Error::other(format!("map {map} archive absent")))?;
        let scene = archive
            .decode_attachment(3, limit)?
            .ok_or_else(|| io::Error::other(format!("map {map} has no scene chain")))?;
        let segments = lycoris_formats::chain::segments(&scene, 65536)?;
        let mut found = None;
        for segment in segments.iter().filter(|s| s.magic == *b"FSS\0") {
            let tree = lycoris_formats::ssf::parse(segment, 65536, 65536)?;
            for bound in lycoris_assets::camera::bind(&tree, &segments, 65536)? {
                let node = tree
                    .nodes
                    .get(bound.node_index)
                    .and_then(|node| node.name)
                    .unwrap_or(&[]);
                if node.starts_with(name) && node.get(name.len()).copied().unwrap_or(0) == 0 {
                    found = Some(bound.record.angle_260);
                }
            }
        }
        let angle =
            found.ok_or_else(|| io::Error::other(format!("map {map} has no camera {name:?}")))?;
        if angle.to_bits() != bits {
            return Err(io::Error::other(format!(
                "map {map} {}: archive {:#010x}, console {bits:#010x}",
                String::from_utf8_lossy(name),
                angle.to_bits()
            )));
        }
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
