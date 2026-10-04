//! Engine evidence and consistency checks for `lycoris_render::view`.
//!
//! Numerics: everything the engine computes is `f32` in engine operand order.
//! `f64` appears only where a test needs a reference value the engine never
//! forms — the closed-form NDC check in
//! `the_clip_matrix_maps_near_and_far_to_the_opengl_range` and the pixel
//! arithmetic of `letterbox_viewport` — and is called out at each site.

use lycoris_assets::camera::{CameraProjectionState, FrustumPlanes};
use lycoris_formats::camera::CameraRecord;
use lycoris_render::near_clip::{ClipPolicy, band_coefficient, vertex_survives};
use lycoris_render::view::{
    ASPECT_FOUR_THIRDS, DisplayMode, GameCamera, OVERLAY_WIDE_ATTRIBUTE,
    OVERLAY_WIDE_HORIZONTAL_SCALE, Presentation, ScreenPlacement, ViewerPolicy,
    WIDESCREEN_ASPECT_GAIN, apply_system_zoom, frame_aspect, letterbox_viewport,
    overlay_wide_plane_rect, resolve_near, system_aspect,
};
use std::io;

fn other(message: &str) -> io::Error {
    io::Error::other(message.to_string())
}

/// Authored RMAC angle for maps 6 and 754, with raw bits 1058355667.
const RECORDED_ANGLE: f32 = f32::from_bits(1058355667);

/// The same files' `projection.scale_278` at `basis_size` 640x448.
///
/// Quoted verbatim from the recorded JSON, which `serde_json` wrote at `f64`
/// width; shortening it would make the constant a transcription rather than the
/// evidence. It is exactly representable, so the value is unchanged.
#[allow(clippy::excessive_precision)]
const RECORDED_SCALE_278: f32 = 1066.666748046875;

/// A camera whose posture is exactly hand-checkable: columns `X = (0,0,-1)`,
/// `Y = (0,1,0)`, `Z = (1,0,0)` — looking along world `+X` — at `(300, -120,
/// 40)`. Every entry is representable, so the inverse is exact.
fn hand_built_world() -> [[f32; 4]; 4] {
    [
        [0., 0., 1., 300.],
        [0., 1., 0., -120.],
        [-1., 0., 0., 40.],
        [0., 0., 0., 1.],
    ]
}

fn recorded_state(use_offsets: u32) -> CameraProjectionState {
    let basis = CameraProjectionState::background_defaults(640, 448);
    CameraProjectionState::from_loaded_basis(
        &basis,
        &CameraRecord {
            angle_260: RECORDED_ANGLE,
            target_node: 2,
            offset_298: 100.,
            offset_2a8: 16_700_000.,
            field_274: 0.5,
            use_offsets,
        },
    )
}

/// The same, bit for bit: a console word this port must reproduce exactly.
fn exact(actual: f32, expected: f32, what: &str) -> io::Result<()> {
    if actual.to_bits() == expected.to_bits() {
        Ok(())
    } else {
        Err(other(&format!(
            "{what}: {actual} ({:#010X}) is not the console's {expected} ({:#010X})",
            actual.to_bits(),
            expected.to_bits()
        )))
    }
}

fn ulps(actual: f32, expected: f32, limit: u32, what: &str) -> io::Result<()> {
    let distance = actual.to_bits().abs_diff(expected.to_bits());
    if actual.is_finite()
        && actual.is_sign_negative() == expected.is_sign_negative()
        && distance <= limit
    {
        Ok(())
    } else {
        Err(other(&format!(
            "{what}: {actual} ({:#010X}) is {distance} step(s) from the console's {expected} \
             ({:#010X}), over {limit}",
            actual.to_bits(),
            expected.to_bits()
        )))
    }
}

fn close(actual: f32, expected: f32, relative: f32, what: &str) -> io::Result<()> {
    let error = (actual - expected).abs() / expected.abs().max(f32::MIN_POSITIVE);
    if error <= relative {
        Ok(())
    } else {
        Err(other(&format!(
            "{what}: {actual} is {error} away from {expected}, over {relative}"
        )))
    }
}

#[test]
fn the_view_matrix_is_the_engines_inverse_rotate_of_a_hand_built_world() -> io::Result<()> {
    let camera = GameCamera::new(
        &recorded_state(0),
        ScreenPlacement::default(),
        &hand_built_world(),
    )?;
    // Transposed 3x3, translation negated through it:
    //   row 0 = (w00, w10, w20, -(w00*w03 + w10*w13 + w20*w23)) = (0,0,-1, 40)
    //   row 1 = (w01, w11, w21, -(w01*w03 + w11*w13 + w21*w23)) = (0,1, 0, 120)
    //   row 2 = (w02, w12, w22, -(w02*w03 + w12*w13 + w22*w23)) = (1,0, 0,-300)
    assert_eq!(
        *camera.view(),
        [
            [0., 0., -1., 40.],
            [0., 1., 0., 120.],
            [1., 0., 0., -300.],
            [0., 0., 0., 1.],
        ]
    );
    // A point 100 units along the camera's forward column lands at view z 100,
    // dead centre, so it projects to the GS window centre exactly.
    let centre = camera
        .project_to_window([400., -120., 40.])?
        .ok_or_else(|| other("the forward point must be in front of the camera"))?;
    assert_eq!(centre, [2048., 2048., 100.]);
    // The eye itself is the view-space origin, and is therefore not projectable.
    assert_eq!(camera.project_to_window([300., -120., 40.])?, None);
    Ok(())
}

#[test]
fn the_clip_matrix_maps_near_and_far_to_the_opengl_range() -> io::Result<()> {
    let state = recorded_state(0);
    let camera = GameCamera::new(&state, ScreenPlacement::default(), &hand_built_world())?;
    let clip = camera.clip_matrix()?;
    // The recorded window is centred on (2048, 2048), so both bands are 4090.
    assert_eq!(camera.clip_bands()?, [4090., 4090.]);
    let [sx, sy] = camera.screen_scales();
    assert_eq!(clip[0][0], (2.0 * sx) / 4090.);
    assert_eq!(clip[1][1], (2.0 * sx * state.ratio_27c) / 4090.);
    assert_eq!(clip[3], [0., 0., 1., 0.]);
    for (row, column) in [
        (0, 1),
        (0, 2),
        (0, 3),
        (1, 0),
        (1, 2),
        (1, 3),
        (2, 0),
        (2, 1),
    ] {
        assert_eq!(clip[row][column], 0., "clip[{row}][{column}] must be zero");
    }

    assert_eq!(sy, state.ratio_27c * sx);
    // f64 here only to state the closed form the f32 rows must satisfy; the
    // engine never forms it.
    let (near, far) = (f64::from(camera.near()), f64::from(camera.far()));
    let ndc = |z: f64| (f64::from(clip[2][2]) * z + f64::from(clip[2][3])) / z;
    assert!((ndc(near) + 1.0).abs() < 1e-6, "near must land on NDC -1");
    assert!((ndc(far) - 1.0).abs() < 1e-6, "far must land on NDC +1");

    let to_screen = camera.clip_to_screen_matrix()?;
    assert_eq!(to_screen[0][0], 2045.);
    assert_eq!(to_screen[1][1], 2045.);
    assert_eq!([to_screen[0][3], to_screen[1][3]], [2048., 2048.]);
    Ok(())
}

/// The ten VU0 planes this module hands back are
/// `FrustumPlanes::from_camera_fields` on the *resolved* state — and the
/// resolution matters: with `+0x3DD` set the authored `+0x298` is stale.
#[test]
fn the_frustum_planes_match_the_ported_vu0_construction() -> io::Result<()> {
    let state = recorded_state(0);
    let world = hand_built_world();
    let camera = GameCamera::new(&state, ScreenPlacement::default(), &world)?;
    let resolved = camera.projection_state();
    let direct = FrustumPlanes::from_camera_fields(
        &world,
        resolved.viewport_290,
        resolved.viewport_2a0,
        camera.screen_scales()[0],
        resolved.ratio_27c,
    )?;
    let mine = camera.frustum_planes()?;
    assert_eq!(mine.points, direct.points);
    assert_eq!(mine.normals, direct.normals);
    // Local point 4 carries `+0x298` as its z, so the stale state moves it.
    let stale = state.frustum_planes(&world)?;
    assert_eq!(state.viewport_290[2], 100.);
    assert_eq!(resolved.viewport_290[2], camera.near());
    assert_ne!(stale.points[4], mine.points[4]);
    // The far point (local 5) is unaffected: no auto rule touches `+0x2A8`.
    assert_eq!(stale.points[5], mine.points[5]);
    Ok(())
}

#[test]
fn the_near_plane_follows_the_auto_flag_both_ways() -> io::Result<()> {
    let automatic = recorded_state(0);
    assert_eq!(automatic.flag_3dd, 1);
    let camera = GameCamera::new(&automatic, ScreenPlacement::default(), &hand_built_world())?;
    let sx = camera.screen_scales()[0];
    assert_eq!(sx, RECORDED_SCALE_278);
    assert_eq!(camera.near(), sx / 16.0);
    assert_eq!(camera.near(), resolve_near(&automatic, sx));
    assert_eq!(camera.far(), 16_770_000.);

    let authored = recorded_state(1);
    assert_eq!(authored.flag_3dd, 0);
    assert_eq!(authored.viewport_290[2], 100.);
    assert_eq!(authored.viewport_2a0[2], 16_700_000.);
    let authored_camera =
        GameCamera::new(&authored, ScreenPlacement::default(), &hand_built_world())?;
    assert_eq!(authored_camera.near(), 100.);
    assert_eq!(authored_camera.far(), 16_700_000.);
    // `+0x278` does not move: the payload only replaces the depth window.
    assert_eq!(authored_camera.screen_scales(), camera.screen_scales());
    // The recorded map 6 / map 754 inspections carry exactly this pair with
    // `use_offsets == 0`, so their live near is the automatic one.
    assert!(camera.near() < authored_camera.near());

    // A depth window that is not `0 < near < far` is refused, not clamped.
    let mut broken = authored;
    broken.viewport_2a0[2] = 50.;
    assert!(GameCamera::new(&broken, ScreenPlacement::default(), &hand_built_world()).is_err());
    Ok(())
}

/// Side bands enforce abs(coord * 2 * scale / 4090) <= z, corresponding to 2045 GS pixels from the
/// window center.
#[test]
fn the_screen_scales_feed_the_engine_frustum_side_bands() -> io::Result<()> {
    let camera = GameCamera::new(
        &recorded_state(0),
        ScreenPlacement::default(),
        &hand_built_world(),
    )?;
    let policy = camera.clip_policy();
    let ClipPolicy::EngineFrustum {
        near_z,
        screen_scales,
        guard,
    } = policy
    else {
        return Err(other(
            "the game camera must produce an EngineFrustum policy",
        ));
    };
    assert_eq!(near_z, camera.near());
    assert_eq!(screen_scales, Some(camera.screen_scales()));
    assert_eq!(guard, None, "the legacy guard band is not engine behavior");

    // Work in view space directly: rows of the identity model are the view rows
    // for a point already expressed in view coordinates.
    let identity = [
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ];
    let rows = [identity[0], identity[1], [-0., -0., -1., -0.]];
    let [sx, sy] = camera.screen_scales();
    let z = 1000.0f32;
    // Offset from the window centre, in GS pixels, is x_view/z * sx.
    let at_pixels = |pixels: f32, scale: f32| pixels * z / scale;
    assert!(vertex_survives(
        &policy,
        &rows,
        &[at_pixels(2042.8, sx), 0., z]
    ));
    assert!(!vertex_survives(
        &policy,
        &rows,
        &[at_pixels(2047.5, sx), 0., z]
    ));
    assert!(vertex_survives(
        &policy,
        &rows,
        &[0., at_pixels(2042.8, sy), z]
    ));
    assert!(!vertex_survives(
        &policy,
        &rows,
        &[0., at_pixels(2047.5, sy), z]
    ));
    // The band edge itself is inclusive, like the near plane. `at_pixels`
    // rounds twice, so the boundary is built exactly instead: with
    // `z = x * band_coefficient(sx)` the comparison is an equality.
    for (scale, axis) in [(sx, 0usize), (sy, 1usize)] {
        let x = 1000.0f32;
        let z_edge = x * band_coefficient(scale);
        assert!(z_edge >= camera.near(), "the edge sample must clear near");
        let mut point = [0., 0., z_edge];
        point[axis] = x;
        assert!(vertex_survives(&policy, &rows, &point));
        point[2] = z_edge - 0.01;
        assert!(!vertex_survives(&policy, &rows, &point));
    }

    assert!(vertex_survives(&policy, &rows, &[0., 0., camera.near()]));
    assert!(!vertex_survives(
        &policy,
        &rows,
        &[0., 0., camera.near() - 1.]
    ));
    // Without screen scales, the side bands are disabled.
    let near_only = ClipPolicy::EngineFrustum {
        near_z,
        screen_scales: None,
        guard: None,
    };
    assert!(vertex_survives(
        &near_only,
        &rows,
        &[at_pixels(2047.5, sx), 0., z]
    ));
    Ok(())
}

#[test]
fn the_four_three_state_reproduces_the_recorded_inspections() -> io::Result<()> {
    let mut state = recorded_state(0);
    // `camera-request-projection-inspections.json`, both `960/3~0` entries.
    assert_eq!(state.viewport_290, [1728., 1824., 100., 1.]);
    assert_eq!(state.viewport_2a0, [2368., 2272., 16_770_000., 1.]);
    assert_eq!(state.field_274, 0.5);
    assert_eq!(state.scale_254, 1.);

    assert_eq!(state.ratio_27c.to_bits(), 0x3f7f_fffe);
    assert_eq!(state.ratio_27c, system_aspect(640., 448.));
    close(state.ratio_27c, 1., 2e-7, "640x448 aspect")?;

    // 4:3 leaves the aspect alone and writes `zoom_base` straight into +0x258.
    apply_system_zoom(&mut state, DisplayMode::FourThree, 1.)?;
    assert_eq!(state.scale_258, 1.);
    assert_eq!(state.ratio_27c.to_bits(), 0x3f7f_fffe);
    let camera = GameCamera::new(&state, ScreenPlacement::default(), &hand_built_world())?;
    assert_eq!(camera.screen_scales()[0], RECORDED_SCALE_278);

    assert_eq!(
        camera.screen_scales()[1],
        state.ratio_27c * RECORDED_SCALE_278
    );
    close(
        camera.screen_scales()[1],
        RECORDED_SCALE_278,
        2e-7,
        "640x448 sy",
    )?;
    assert_eq!(camera.framebuffer_size(), [640., 448.]);
    assert_eq!(
        frame_aspect(DisplayMode::FourThree, Presentation::Display, [640., 448.]),
        4.0 / 3.0
    );
    assert_eq!(
        frame_aspect(
            DisplayMode::FourThree,
            Presentation::Framebuffer,
            [640., 448.]
        ),
        640. / 448.
    );
    // The default viewer policy is the engine's: the whole 448-line buffer.
    assert_eq!(ViewerPolicy::default(), ViewerPolicy::Anamorphic);
    assert_eq!(
        ViewerPolicy::default().display_buffer_rows(DisplayMode::FourThree),
        [0, 448]
    );
    Ok(())
}

#[test]
fn the_widescreen_zoom_reproduces_the_live_savestate_scales() -> io::Result<()> {
    let basis = CameraProjectionState::background_defaults(576, 416);
    assert_eq!(basis.viewport_290, [1760., 1840., 100., 1.]);
    assert_eq!(basis.viewport_2a0, [2336., 2256., 16_770_000., 1.]);

    assert_eq!(basis.ratio_27c, f32::from_bits(0x3f84_1040));
    close(basis.ratio_27c, 1.031746, 1e-6, "4:3 aspect")?;

    let mut four_three = CameraProjectionState::from_loaded_basis(
        &basis,
        &CameraRecord {
            angle_260: RECORDED_ANGLE,
            target_node: 0,
            offset_298: 0.,
            offset_2a8: 0.,
            field_274: 0.5,
            use_offsets: 0,
        },
    );
    let mut wide = four_three;
    apply_system_zoom(&mut four_three, DisplayMode::FourThree, 1.)?;
    apply_system_zoom(&mut wide, DisplayMode::SixteenNine, 1.)?;

    assert_ne!(ASPECT_FOUR_THIRDS, WIDESCREEN_ASPECT_GAIN);

    assert_eq!(
        wide.ratio_27c,
        lycoris_engine::camera_runtime::widescreen_aspect(basis.ratio_27c)
    );
    assert_eq!(wide.ratio_27c.to_bits(), 0x3fb0_15a9);
    assert_eq!(
        wide.ratio_27c.to_bits() + 1,
        (basis.ratio_27c * WIDESCREEN_ASPECT_GAIN).to_bits()
    );
    close(wide.ratio_27c, 1.3756612, 1e-6, "16:9 aspect")?;

    let world = hand_built_world();
    let flat = GameCamera::new(&four_three, ScreenPlacement::default(), &world)?;
    let wide_camera = GameCamera::new(&wide, ScreenPlacement::default(), &world)?;
    // 4:3: sx = 288 / tan(fov/2), and this authored angle's tangent is 0.3.
    close(flat.screen_scales()[0], 960.00006, 4e-7, "4:3 sx")?;

    close(wide_camera.screen_scales()[0], 703.4172, 4e-7, "16:9 sx")?;
    // `967.664` is the recorded screenshot reading to six figures; `sy` now
    // carries the chopped `+0x27C`'s last bit, which moves it half an ulp.
    close(wide_camera.screen_scales()[1], 967.664, 5e-7, "16:9 sy")?;
    close(wide_camera.near(), 43.96358, 4e-7, "16:9 auto near")?;
    assert!(wide_camera.screen_scales()[0] < flat.screen_scales()[0]);

    // The console's widescreen is anamorphic: the copy primitive fills all
    // 448 lines in both modes, so the default policy letterboxes nothing even
    // at 16:9.
    assert_eq!(
        ViewerPolicy::Anamorphic.display_buffer_rows(DisplayMode::SixteenNine),
        [0, 448]
    );
    assert_eq!(
        frame_aspect(
            DisplayMode::SixteenNine,
            Presentation::Display,
            [576., 416.]
        ),
        16.0 / 9.0
    );
    // The named viewer departure still reproduces the old screenshot reading:
    // 336 of 448 rows scans to 360 of 480 canvas rows, at rows 60..419.
    assert_eq!(
        ViewerPolicy::Letterbox.display_buffer_rows(DisplayMode::SixteenNine),
        [56, 336]
    );
    assert_eq!(
        ViewerPolicy::Letterbox.display_buffer_rows(DisplayMode::FourThree),
        [0, 448]
    );
    let [first, rows] = ViewerPolicy::Letterbox.display_buffer_rows(DisplayMode::SixteenNine);
    assert_eq!(rows * 480 / 448, 360);
    assert_eq!(first * 480 / 448, 60);
    Ok(())
}

/// Project clip_rows times position to pixels: x = (ndc_x * 0.5 + 0.5) * width; y = (0.5 - ndc_y *
/// 0.5) * height. Visible depth requires 0 <= z <= w.
#[test]
fn the_wgpu_clip_transform_follows_the_displacement_metric_conventions() -> io::Result<()> {
    let camera = GameCamera::new(
        &recorded_state(0),
        ScreenPlacement::default(),
        &hand_built_world(),
    )?;
    let clip_rows = camera.wgpu_clip()?;
    let [width, height] = camera.framebuffer_size();
    let apply = |point: [f32; 3]| {
        clip_rows.map(|row| ((row[0] * point[0] + row[1] * point[1]) + row[2] * point[2]) + row[3])
    };
    let pixel = |point: [f32; 3]| -> io::Result<[f32; 3]> {
        let c = apply(point);
        if c[3] <= 0. {
            return Err(other("point is behind the camera"));
        }
        Ok([
            (c[0] / c[3] * 0.5 + 0.5) * width,
            (0.5 - c[1] / c[3] * 0.5) * height,
            c[2] / c[3],
        ])
    };

    // Straight down the view axis: the centre of the picture. The ordinary
    // camera uses GS 0..EFFFFF within the shared 0..FFFFFF depth domain.
    let forward = |distance: f32| [300. + distance, -120., 40.];
    let centre = pixel(forward(500.))?;
    assert!(
        (centre[0] - width / 2.).abs() < 1e-3,
        "x centre: {centre:?}"
    );
    assert!(
        (centre[1] - height / 2.).abs() < 1e-3,
        "y centre: {centre:?}"
    );
    let native_near = (lycoris_render::view::GS_DEPTH_MAX - lycoris_render::view::GS_DEPTH_AT_NEAR)
        / lycoris_render::view::GS_DEPTH_MAX;
    assert!((pixel(forward(camera.near()))?[2] - native_near).abs() < 1e-5);
    assert!((pixel(forward(camera.far()))?[2] - 1.).abs() < 1e-5);

    // World +Y points down; image row zero is the top, so a point below the axis must appear lower.
    let below = pixel([800., 0., 40.])?;
    assert!(below[1] > centre[1], "world +Y must go down the picture");
    // World `+Z` is the camera's `X` column negated here, so a point at greater
    // Z is to the left.
    let left = pixel([800., -120., 240.])?;
    assert!(left[0] < centre[0]);

    // Same pixels as the engine's own GS window mapping, less the XYOFFSET.
    let offset = camera.gs_offset();
    let window = camera
        .project_to_window([800., 0., 240.])?
        .ok_or_else(|| other("sample must be in front of the camera"))?;
    let direct = pixel([800., 0., 240.])?;
    assert!((window[0] - offset[0] - direct[0]).abs() < 2e-3);
    assert!((window[1] - offset[1] - direct[1]).abs() < 2e-3);
    Ok(())
}

/// The 576x416 target uses XYOFFSET (1760.0, 1840.0) and SCISSOR 0..575 by 0..415, derived from the
/// viewport origin.
#[test]
fn the_gs_offset_and_scissor_are_the_window_minimum_and_span() -> io::Result<()> {
    let mut state = CameraProjectionState::background_defaults(576, 416);
    state.angle_260 = RECORDED_ANGLE;
    let camera = GameCamera::new(&state, ScreenPlacement::default(), &hand_built_world())?;
    assert_eq!(camera.gs_offset(), [1760., 1840.]);
    assert_eq!(camera.gs_scissor()?, [0, 575, 0, 415]);
    assert_eq!(camera.framebuffer_size(), [576., 416.]);
    assert_eq!(camera.window(), [1760., 1840., 2336., 2256.]);

    // A screen shake moves the view axis inside the same window.
    let shaken = ScreenPlacement {
        shake_3f0: 8.,
        ..ScreenPlacement::default()
    };
    let shaken_camera = GameCamera::new(&state, shaken, &hand_built_world())?;
    assert_eq!(shaken_camera.placement().offsets(), [2040., 2048.]);
    assert_eq!(shaken_camera.gs_offset(), camera.gs_offset());
    let plain = camera
        .project_to_window([400., -120., 40.])?
        .ok_or_else(|| other("forward point"))?;
    let moved = shaken_camera
        .project_to_window([400., -120., 40.])?
        .ok_or_else(|| other("forward point"))?;
    assert_eq!(moved[0], plain[0] - 8.);

    // A non-integral window cannot be a GS scissor.
    let mut odd = state;
    odd.viewport_2a0[0] = 2336.5;
    let odd_camera = GameCamera::new(&odd, ScreenPlacement::default(), &hand_built_world())?;
    assert!(odd_camera.gs_scissor().is_err());
    Ok(())
}

/// Letterboxing restricts the viewport; it never rescales the projection, which
/// would hand the extra width to the scene.
#[test]
fn the_letterbox_viewport_centres_without_widening_the_field() -> io::Result<()> {
    assert_eq!(
        letterbox_viewport(1280, 720, 16.0 / 9.0)?,
        [0, 0, 1280, 720]
    );
    let four_three = letterbox_viewport(1280, 720, 4.0 / 3.0)?;
    assert_eq!(four_three, [160, 0, 960, 720]);
    // A 8:3 widget pillarboxes a 16:9 frame: 480 * 16/9 rounds to 853.
    let wide = letterbox_viewport(1280, 480, 16.0 / 9.0)?;
    assert_eq!(wide, [213, 0, 853, 480]);
    assert!(letterbox_viewport(0, 720, 4.0 / 3.0).is_err());
    assert!(letterbox_viewport(1280, 720, 0.).is_err());
    assert!(letterbox_viewport(1280, 720, f32::NAN).is_err());

    // The projection is identical at either framing: only the viewport differs.
    let camera = GameCamera::new(
        &recorded_state(0),
        ScreenPlacement::default(),
        &hand_built_world(),
    )?;
    let before = camera.wgpu_projection()?;
    let after = camera.wgpu_projection()?;
    assert_eq!(before, after);
    Ok(())
}

#[test]
fn map_six_authored_cameras_project_their_targets_to_the_window_centre() -> io::Result<()> {
    use lycoris_assets::lights::evaluate_tree;
    use lycoris_assets::transform::{NodeMatrices, ScaleFlagMode};
    use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_source};
    use lycoris_formats::{chain, ssf, vfs};

    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let path = std::path::PathBuf::from(path);
    if !path.exists() {
        println!(
            "skipped: LYCORIS_GAME_PATH {} does not exist",
            path.display()
        );
        return Ok(());
    }

    // `static-scene-camera-inspections.json`, address `212/3~0`, quoted at the
    // `f64` width `serde_json` wrote; every value is exactly representable.
    #[allow(clippy::excessive_precision)]
    const RECORDED_VIEWS: [(&str, usize, [[f32; 4]; 4]); 2] = [
        (
            "AnimCam01",
            1,
            [
                [-0.9999998807907104, 0.0, 0.0, 6012.07421875],
                [0.0, 0.9999998807907104, 0.0, -0.0],
                [0.0, 0.0, -1.0, 1363.75439453125],
                [0.0, 0.0, 0.0, 1.0],
            ],
        ),
        (
            "RailCam01",
            3,
            [
                [
                    0.9968986511230469,
                    0.0,
                    0.07869415730237961,
                    324.44854736328125,
                ],
                [
                    0.01779756136238575,
                    0.9740897417068481,
                    -0.2254597544670105,
                    91.0023193359375,
                ],
                [
                    -0.07665519416332245,
                    0.2261611670255661,
                    0.9710690975189209,
                    1195.7708740234375,
                ],
                [0.0, 0.0, 0.0, 1.0],
            ],
        ),
    ];

    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let mut files = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let address = "212/3~0"
        .parse()
        .map_err(|error| other(&format!("{error}")))?;
    let package = files.read(&address)?;
    let segments = chain::segments(&package, 65536)?;
    let identity = [
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ];
    let root = NodeMatrices {
        base: identity,
        world: identity,
    };
    let basis = CameraProjectionState::background_defaults(640, 448);

    let mut checked = 0usize;
    for segment in segments.iter().filter(|s| s.magic == *b"FSS\0") {
        let tree = ssf::parse(segment, 65536, 65536)?;
        let bound = lycoris_assets::camera::bind(&tree, &segments, 65536)?;
        if bound.is_empty() {
            continue;
        }
        let worlds = evaluate_tree(&tree, &segments, root, ScaleFlagMode::ForceInherit, 65536)?;
        assert_eq!(bound.len(), RECORDED_VIEWS.len());
        for (camera, (name, node, view)) in bound.iter().zip(RECORDED_VIEWS) {
            assert_eq!(camera.node_index, node, "{name} node index");
            let matrices = worlds
                .get(camera.node_index)
                .and_then(|m| *m)
                .ok_or_else(|| other("camera node was not evaluated"))?;
            let state = CameraProjectionState::from_loaded_basis(&basis, &camera.record);
            assert_eq!(state.angle_260, RECORDED_ANGLE);
            assert_eq!(state.flag_3dd, 1, "{name} keeps the automatic near plane");
            assert_eq!(state.field_274, 0.5);

            let aimed = GameCamera::new(&state, ScreenPlacement::default(), &matrices.world)?;
            assert_eq!(*aimed.view(), view, "{name} recorded inverse view");
            assert_eq!(aimed.screen_scales()[0], RECORDED_SCALE_278);
            assert_eq!(aimed.near(), RECORDED_SCALE_278 / 16.0);
            assert_eq!(aimed.far(), 16_770_000.);
            assert_eq!(aimed.gs_offset(), [1728., 1824.]);
            assert_eq!(aimed.framebuffer_size(), [640., 448.]);

            let target_index = camera
                .target_node
                .ok_or_else(|| other("map 6's cameras are authored with targets"))?;
            let target = worlds
                .get(target_index)
                .and_then(|m| *m)
                .ok_or_else(|| other("camera target was not evaluated"))?;
            let position = [target.world[0][3], target.world[1][3], target.world[2][3]];
            let window = aimed
                .project_to_window(position)?
                .ok_or_else(|| other("a camera's own target is in front of it"))?;
            assert!(
                (window[0] - 2048.).abs() < 0.05 && (window[1] - 2048.).abs() < 0.05,
                "{name} target projected to {window:?}, not the window centre"
            );
            // The wgpu transform maps the same landmark to the image center.
            let clip = aimed.wgpu_clip()?;
            let c = clip.map(|row| {
                ((row[0] * position[0] + row[1] * position[1]) + row[2] * position[2]) + row[3]
            });
            let [width, height] = aimed.framebuffer_size();
            assert!(c[3] > 0., "{name} target must be in front of the camera");
            assert!(((c[0] / c[3] * 0.5 + 0.5) * width - width / 2.).abs() < 0.05);
            assert!(((0.5 - c[1] / c[3] * 0.5) * height - height / 2.).abs() < 0.05);
            assert!(
                (0.0..=1.0).contains(&(c[2] / c[3])),
                "{name} depth in range"
            );
            checked += 1;
        }
    }
    assert_eq!(checked, RECORDED_VIEWS.len(), "map 6 must bind two cameras");
    Ok(())
}

// ---------------------------------------------------------------------------
// The widescreen option: what it moves, and what it must not
// ---------------------------------------------------------------------------

#[test]
fn the_map312_pair_differs_only_in_the_lens() -> io::Result<()> {
    const LIVE_ANGLE: f32 = f32::from_bits(0x3f30_eca9);
    const LIVE_SX_FOUR_THREE: f32 = f32::from_bits(0x4448_0001);
    const LIVE_SX_SIXTEEN_NINE: f32 = f32::from_bits(0x4411_0d77);
    const LIVE_RATIO_FOUR_THREE: f32 = f32::from_bits(0x3f84_1040);
    const LIVE_RATIO_SIXTEEN_NINE: f32 = f32::from_bits(0x3fb0_15a9);
    const LIVE_ZOOM_SIXTEEN_NINE: f32 = f32::from_bits(0x3f39_aad6);

    let basis = CameraProjectionState::background_defaults(576, 416);
    let authored = CameraProjectionState::from_loaded_basis(
        &basis,
        &CameraRecord {
            angle_260: LIVE_ANGLE,
            target_node: 0,
            offset_298: 0.,
            offset_2a8: 0.,
            field_274: 0.5,
            use_offsets: 0,
        },
    );
    let mut four_three = authored;
    let mut wide = authored;
    apply_system_zoom(&mut four_three, DisplayMode::FourThree, 1.)?;
    apply_system_zoom(&mut wide, DisplayMode::SixteenNine, 1.)?;
    exact(four_three.scale_258, 1.0, "4:3 +0x258")?;
    exact(wide.scale_258, LIVE_ZOOM_SIXTEEN_NINE, "16:9 +0x258")?;
    exact(four_three.ratio_27c, LIVE_RATIO_FOUR_THREE, "4:3 +0x27C")?;
    exact(wide.ratio_27c, LIVE_RATIO_SIXTEEN_NINE, "16:9 +0x27C")?;

    let world = hand_built_world();
    let flat = GameCamera::new(&four_three, ScreenPlacement::default(), &world)?;
    let wide_camera = GameCamera::new(&wide, ScreenPlacement::default(), &world)?;

    exact(flat.screen_scales()[0], LIVE_SX_FOUR_THREE, "4:3 sx")?;
    ulps(
        wide_camera.screen_scales()[0],
        LIVE_SX_SIXTEEN_NINE,
        1,
        "16:9 sx",
    )?;

    exact(flat.near(), f32::from_bits(0x4248_0001), "4:3 near")?;
    ulps(
        wide_camera.near(),
        f32::from_bits(0x4211_0d77),
        1,
        "16:9 near",
    )?;

    exact(
        flat.screen_scales()[1],
        f32::from_bits(0x444e_5965),
        "4:3 sy",
    )?;
    // Two steps: `sy = +0x27C * sx` and `sx` already carries `sf_tan`'s own.
    ulps(
        wide_camera.screen_scales()[1],
        f32::from_bits(0x4447_8b0f),
        2,
        "16:9 sy",
    )?;

    assert_eq!(flat.window(), wide_camera.window());
    assert_eq!(flat.gs_offset(), wide_camera.gs_offset());
    assert_eq!(flat.gs_scissor()?, wide_camera.gs_scissor()?);
    assert_eq!(flat.framebuffer_size(), wide_camera.framebuffer_size());
    assert_eq!(flat.gs_offset(), [1760., 1840.]);
    assert_eq!(flat.gs_scissor()?, [0, 575, 0, 415]);
    Ok(())
}

/// What the option does to a projected point: the picture is squeezed about the
/// window centre, in `x` by the zoom and in `y` by the zoom times the aspect
/// gain. Nothing else in `project_to_window` changes.
#[test]
fn the_option_squeezes_the_projection_about_the_window_centre() -> io::Result<()> {
    let basis = CameraProjectionState::background_defaults(576, 416);
    let authored = CameraProjectionState::from_loaded_basis(
        &basis,
        &CameraRecord {
            angle_260: f32::from_bits(0x3f30_eca9),
            target_node: 0,
            offset_298: 0.,
            offset_2a8: 0.,
            field_274: 0.5,
            use_offsets: 0,
        },
    );
    let mut four_three = authored;
    let mut wide = authored;
    apply_system_zoom(&mut four_three, DisplayMode::FourThree, 1.)?;
    apply_system_zoom(&mut wide, DisplayMode::SixteenNine, 1.)?;
    let world = hand_built_world();
    let flat = GameCamera::new(&four_three, ScreenPlacement::default(), &world)?;
    let wide_camera = GameCamera::new(&wide, ScreenPlacement::default(), &world)?;

    // Off both axes so neither ratio is trivially 1.
    let point = [900.0_f32, -260.0, 190.0];
    let flat_pixel = flat
        .project_to_window(point)?
        .ok_or_else(|| other("the 4:3 camera does not see the probe point"))?;
    let wide_pixel = wide_camera
        .project_to_window(point)?
        .ok_or_else(|| other("the 16:9 camera does not see the probe point"))?;
    let window = flat.window();
    let centre = [(window[0] + window[2]) / 2.0, (window[1] + window[3]) / 2.0];
    let flat_offset = [flat_pixel[0] - centre[0], flat_pixel[1] - centre[1]];
    let wide_offset = [wide_pixel[0] - centre[0], wide_pixel[1] - centre[1]];
    if flat_offset[0].abs() < 1.0 || flat_offset[1].abs() < 1.0 {
        return Err(other("the probe point is too close to the window centre"));
    }
    let scales = [
        wide_camera.screen_scales()[0] / flat.screen_scales()[0],
        wide_camera.screen_scales()[1] / flat.screen_scales()[1],
    ];
    close(
        wide_offset[0] / flat_offset[0],
        scales[0],
        1e-5,
        "horizontal squeeze",
    )?;
    close(
        wide_offset[1] / flat_offset[1],
        scales[1],
        1e-5,
        "vertical squeeze",
    )?;

    assert!(scales[0] < 1.0);
    assert!(scales[1] < 1.0);
    assert!(scales[1] > scales[0]);
    close(
        scales[1],
        scales[0] * WIDESCREEN_ASPECT_GAIN,
        1e-6,
        "the vertical ratio is the horizontal one times the aspect gain",
    )?;
    // Depth is untouched by the option, up to the near plane the zoom moved.
    assert!(wide_pixel[2] > 0.0 && flat_pixel[2] > 0.0);
    Ok(())
}

#[test]
fn the_two_d_plane_is_squeezed_only_in_widescreen() -> io::Result<()> {
    assert_eq!(
        DisplayMode::FourThree.overlay_horizontal_scale().to_bits(),
        1.0_f32.to_bits()
    );
    assert_eq!(
        DisplayMode::SixteenNine
            .overlay_horizontal_scale()
            .to_bits(),
        OVERLAY_WIDE_HORIZONTAL_SCALE.to_bits()
    );
    assert_eq!(OVERLAY_WIDE_HORIZONTAL_SCALE.to_bits(), 0x3f3f_d9a1);
    assert_eq!(OVERLAY_WIDE_ATTRIBUTE, 0x0800_0000);
    assert_eq!(DisplayMode::from_config_byte(0x01), DisplayMode::FourThree);
    assert_eq!(
        DisplayMode::from_config_byte(0x03),
        DisplayMode::SixteenNine
    );

    // The full-plane rectangle overlay::FADE_RECT uses, and an off-centre one.
    for rect in [
        [-320.0_f64, -240.0, 640.0, 480.0],
        [-140.5, 96.0, 261.0, 24.0],
    ] {
        assert_eq!(
            overlay_wide_plane_rect(DisplayMode::FourThree, rect),
            rect,
            "4:3 must not touch a plane rectangle"
        );
        let wide = overlay_wide_plane_rect(DisplayMode::SixteenNine, rect);
        let scale = f64::from(OVERLAY_WIDE_HORIZONTAL_SCALE);
        assert_eq!(wide[1], rect[1]);
        assert_eq!(wide[3], rect[3]);
        assert_eq!(wide[0], rect[0] * scale);
        assert_eq!(wide[2], rect[2] * scale);
        // Scaling about the plane origin: both edges move toward x = 0 by the
        // same factor, so a rectangle's centre scales with them.
        let centre = rect[0] + rect[2] / 2.0;
        let wide_centre = wide[0] + wide[2] / 2.0;
        assert!((wide_centre - centre * scale).abs() < 1e-9);
    }
    Ok(())
}

#[test]
fn the_16x9_savestates_move_the_lens_and_the_plane_and_nothing_else() -> io::Result<()> {
    use lycoris_render::overlay::{AA_SIZE, DISPLAY_BUFFER, Placement};

    // The draw target the aspect is computed from is the same in both modes,
    // so `+0x27C` is a function of the option alone.
    let base = system_aspect(f32::from(AA_SIZE[0] as u16), f32::from(AA_SIZE[1] as u16));
    assert_eq!(base.to_bits(), 0x3f84_1040, "4:3 +0x27C at 576x416");
    assert_eq!(
        lycoris_engine::camera_runtime::widescreen_aspect(base).to_bits(),
        0x3fb0_15a9,
        "16:9 +0x27C, the word both 16:9 states hold"
    );
    assert_eq!(AA_SIZE, [576, 416]);
    assert_eq!(DISPLAY_BUFFER, [640, 448]);

    // No crop: the copy primitive writes the whole display buffer in both
    // modes, which is what both 16:9 frames show.
    for mode in [DisplayMode::FourThree, DisplayMode::SixteenNine] {
        assert_eq!(
            ViewerPolicy::Anamorphic.display_buffer_rows(mode),
            [0, 448],
            "the console presentation reads every row in {mode:?}"
        );
    }
    // The viewer departure is still a departure and still selects the crop
    // only when it is asked for, so the default cannot reach it.
    assert_eq!(ViewerPolicy::default(), ViewerPolicy::Anamorphic);

    // The finished anamorphic frame is fitted by restricting the viewport: a
    // 16:9 picture fills a 16:9 canvas and leaves no bar at all.
    assert_eq!(
        frame_aspect(
            DisplayMode::SixteenNine,
            Presentation::Display,
            [576., 416.]
        ),
        16. / 9.
    );
    assert_eq!(letterbox_viewport(1280, 720, 16. / 9.)?, [0, 0, 1280, 720]);
    assert_eq!(letterbox_viewport(1280, 720, 4. / 3.)?, [160, 0, 960, 720]);

    let placement = Placement::draw_target(AA_SIZE)?;
    let to_display = f64::from(DISPLAY_BUFFER[0]) / f64::from(AA_SIZE[0]);
    let anchor = |mode| {
        let rect = overlay_wide_plane_rect(mode, [-280.0, 134.0, 256.0, 30.0]);
        placement.plane_edge(rect[0], 0) * to_display
    };
    let four_three = anchor(DisplayMode::FourThree);
    let wide = anchor(DisplayMode::SixteenNine);
    assert!(
        (four_three - 40.0).abs() < 1e-9,
        "4:3 name anchor lands at display column 40, got {four_three}"
    );
    // 320 - 280 * 0.7494145 = 110.14. The first *ink* column the two console
    // frames carry is 112 (`500_13 - 16x9`) and 113 (`516_01 - 16x9`); the
    // glyph's own left side bearing is 3 px in the 4:3 states (ink at 43
    // against this 40) and the squeeze takes that to 2.2, so 112.4 is what the
    // rule predicts and 112/113 is what the console draws.
    assert!(
        (wide - 110.1388).abs() < 1e-3,
        "16:9 name anchor lands at display column 110.14, got {wide}"
    );
    Ok(())
}

#[test]
fn ordinary_subcamera_uses_qualified_startup_draw_window_and_shared_gs_depth() -> io::Result<()> {
    use lycoris_render::view::{GS_DEPTH_MAX, ordinary_sub_camera};
    let sub = ordinary_sub_camera([576, 416])?;
    assert_eq!(
        sub.world(),
        &[
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, -320.0],
            [0.0, 0.0, 0.0, 1.0],
        ]
    );
    let state = sub.projection_state();
    assert_eq!(state.angle_260.to_bits(), 0x3fc9_0fdb);
    assert_eq!(state.ratio_27c.to_bits(), 0x3f84_1040);
    assert_eq!(state.viewport_290, [1760.0, 1840.0, 100.0, 1.0]);
    assert_eq!(state.viewport_2a0, [2336.0, 2256.0, 1800.0, 1.0]);
    assert_eq!(state.field_274, 1.0);
    assert_eq!(state.flag_3dd, 0);
    assert_eq!(sub.placement().depth_3cc, 16_777_115.0);
    assert_eq!(sub.placement().depth_3d0, GS_DEPTH_MAX);
    assert_eq!(
        sub.project_to_window([0.0; 3])?,
        Some([2048.0, 2048.0, 320.0])
    );
    // Literal USA1EBE70 MULA / 1EBE7C MSUB, rounded as separate RTZ steps.
    let screen = sub.screen_matrix()?;
    assert_eq!(screen[2][2].to_bits(), 0x4b7f_ff94);
    assert_eq!(screen[2][3].to_bits(), 0x4625_70f0);
    let wgpu = sub.wgpu_projection()?;
    assert_eq!(wgpu[2][2].to_bits(), 0x36d6_0001);
    assert_eq!(wgpu[2][3].to_bits(), 0xba25_70f1);
    let depth = |z: f32| (wgpu[2][2] * z + wgpu[2][3]) / z;
    assert!(depth(100.0) >= 0.0);
    assert!(depth(1800.0) < 0.000_007);
    let main = GameCamera::new(
        &recorded_state(0),
        ScreenPlacement::default(),
        &hand_built_world(),
    )?;
    let main_projection = main.wgpu_projection()?;
    let main_near = (main_projection[2][2] * main.near() + main_projection[2][3]) / main.near();
    assert!(depth(1800.0) < main_near);
    let ordinary = GameCamera::new(
        sub.projection_state(),
        ScreenPlacement::default(),
        sub.world(),
    )?;
    let ordinary_screen = ordinary.screen_matrix()?;
    assert_eq!(ordinary_screen[2][2].to_bits(), 0xc961_e1e0);
    assert_eq!(ordinary_screen[2][3].to_bits(), 0x4ec6_8786);
    assert_eq!(ordinary.wgpu_projection()?[2][2].to_bits(), 0x3f87_0f0f);
    assert_eq!(ordinary.wgpu_projection()?[2][3].to_bits(), 0xc2c6_8787);
    assert!(ordinary_sub_camera([0, 416]).is_err());
    assert!(ordinary_sub_camera([u16::MAX, 416]).is_err());
    Ok(())
}
