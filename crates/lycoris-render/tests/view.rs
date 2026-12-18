//! Recorded-value and consistency checks for `lycoris_render::view`.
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
    ASPECT_FOUR_THIRDS, DisplayMode, GameCamera, Presentation, ScreenPlacement, ViewerPolicy,
    WIDESCREEN_ASPECT_GAIN, apply_system_zoom, frame_aspect, resolve_near,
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
/// width, so it matches the recording exactly. It is exactly representable, so
/// the value is unchanged.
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
/// `FrustumPlanes::from_camera_fields` on the *resolved* state, and the
/// resolution matters: with `flag_3dd` set the authored near
/// (`viewport_290[2]`) is stale.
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
    // Local point 4 carries the near as its z, so the stale state moves it.
    let stale = state.frustum_planes(&world)?;
    assert_eq!(state.viewport_290[2], 100.);
    assert_eq!(resolved.viewport_290[2], camera.near());
    assert_ne!(stale.points[4], mine.points[4]);
    // The far point (local 5) is unaffected: no auto rule touches the far.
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
    // The focal scale does not move: the payload only replaces the depth
    // window.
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
        scissor_depth,
    } = policy;
    assert_eq!(near_z, camera.near());
    assert_eq!(screen_scales, Some(camera.screen_scales()));
    // The recorded field_274 of 0.5 puts the scissor depth at half the focal
    // scale.
    assert_eq!(scissor_depth, Some(camera.screen_scales()[0] * 0.5));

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
        scissor_depth: None,
    };
    assert!(vertex_survives(
        &near_only,
        &rows,
        &[at_pixels(2047.5, sx), 0., z]
    ));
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
    // carries the chopped `ratio_27c`'s last bit, which moves it half an ulp.
    close(wide_camera.screen_scales()[1], 967.664, 5e-7, "16:9 sy")?;
    close(wide_camera.near(), 43.96358, 4e-7, "16:9 auto near")?;
    assert!(wide_camera.screen_scales()[0] < flat.screen_scales()[0]);

    // The game's widescreen is anamorphic: the copy primitive fills all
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

// ---------------------------------------------------------------------------
// The widescreen option: what it moves, and what it must not
// ---------------------------------------------------------------------------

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
    // The background camera's initial depth words, 0xFC0000 and 0xFF7FFF,
    // which every dump that resolves the 2D camera holds.
    assert_eq!(sub.placement().depth_3cc, 16_515_072.0);
    assert_eq!(sub.placement().depth_3d0, 16_744_447.0);
    assert_eq!(
        sub.project_to_window([0.0; 3])?,
        Some([2048.0, 2048.0, 320.0])
    );
    // MULA and MSUB as separate chopped steps, `div.s` rounded to nearest:
    // the dumps' stored 2D camera words.
    let screen = sub.screen_matrix()?;
    assert_eq!(screen[2][2].to_bits(), 0x4b7b_cb4b);
    assert_eq!(screen[2][3].to_bits(), 0x4bb9_4b16);
    // Host maths of the wgpu depth attachment from those lanes.
    let wgpu = sub.wgpu_projection()?;
    assert_eq!(wgpu[2][2].to_bits(), 0x3c86_9681);
    assert_eq!(wgpu[2][3].to_bits(), 0xbfb9_4b17);
    let depth = |z: f32| (wgpu[2][2] * z + wgpu[2][3]) / z;
    let attachment = |gs_z: f32| (GS_DEPTH_MAX - gs_z) / GS_DEPTH_MAX;
    assert!((depth(100.0) - attachment(16_744_447.0)).abs() < 1e-6);
    assert!((depth(1800.0) - attachment(16_515_072.0)).abs() < 1e-6);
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
    // Depth words 0 / 15728639: `div.s` rounds to nearest (the truncated
    // quotient is 0xC961E1E0).
    assert_eq!(ordinary_screen[2][2].to_bits(), 0xc961_e1e1);
    assert_eq!(ordinary_screen[2][3].to_bits(), 0x4ec6_8786);
    assert_eq!(ordinary.wgpu_projection()?[2][2].to_bits(), 0x3f87_0f10);
    assert_eq!(ordinary.wgpu_projection()?[2][3].to_bits(), 0xc2c6_8787);
    assert!(ordinary_sub_camera([0, 416]).is_err());
    assert!(ordinary_sub_camera([u16::MAX, 416]).is_err());
    Ok(())
}

/// A camera's stored centre and its two depth words (through `cvt.s.w`) place
/// the screen; a frame with no store keeps the placement the renderer always
/// drew with.
#[test]
fn a_camera_frame_places_its_stored_centre_and_depth_words() -> io::Result<()> {
    use lycoris_engine::camera_runtime::{CameraSystem, TickInput};
    let basis = CameraProjectionState::background_defaults(576, 416);
    let mut frame = CameraSystem::new().frame(&TickInput::default())?;
    let (_, placement, _) = lycoris_render::view::apply_camera_frame(&basis, &frame);
    assert_eq!(placement, ScreenPlacement::default());
    frame.centre_284 = Some(2000.0);
    frame.centre_288 = Some(2100.0);
    frame.depth_3cc = Some(16);
    frame.depth_3d0 = Some(0x00ff_ffff);
    let (_, placement, _) = lycoris_render::view::apply_camera_frame(&basis, &frame);
    assert_eq!(placement.offsets(), [2000.0, 2100.0]);
    assert_eq!(placement.depth_3cc, 16.0);
    assert_eq!(placement.depth_3d0, 16_777_215.0);
    Ok(())
}

/// Fit to window: Hor+ above 16:9, Vert+ below, capped at E_max, and the
/// composed frame itself when the shape is exactly 16:9.
#[test]
fn the_fit_canvas_extends_one_axis_up_to_the_cap() {
    use lycoris_render::view::{CanvasExtent, FIT_EXTENSION_MAX};
    let wide = 16.0f32 / 9.0;
    assert!(CanvasExtent::for_aspect(1280.0 / 720.0, wide, FIT_EXTENSION_MAX).is_none());
    let ultrawide = CanvasExtent::for_aspect(21.0 / 9.0, wide, FIT_EXTENSION_MAX);
    assert!((ultrawide.x - 21.0 / 16.0).abs() < 1e-6 && ultrawide.y == 1.0);
    let square = CanvasExtent::for_aspect(1.0, wide, FIT_EXTENSION_MAX);
    assert!(square.x == 1.0 && (square.y - wide).abs() < 1e-6);
    assert_eq!(
        CanvasExtent::for_aspect(48.0 / 9.0, wide, FIT_EXTENSION_MAX),
        CanvasExtent { x: 2.0, y: 1.0 }
    );
    assert_eq!(
        CanvasExtent::for_aspect(0.5, wide, FIT_EXTENSION_MAX),
        CanvasExtent { x: 1.0, y: 2.0 }
    );
    // The composed frame is the middle half of a capped Hor+ canvas.
    assert_eq!(
        CanvasExtent { x: 2.0, y: 1.0 }.composed_fraction(),
        [0.25, 0.0, 0.75, 1.0]
    );
    let window = [1760.0, 1840.0, 2336.0, 2256.0];
    assert_eq!(CanvasExtent::NONE.extend_window(window), window);
    assert_eq!(
        CanvasExtent { x: 2.0, y: 1.0 }.extend_window(window),
        [1472.0, 1840.0, 2624.0, 2256.0]
    );
}

/// The canvas widens the visible window and the culling planes while the
/// focal length, the near plane and the screen matrix stay unchanged.
#[test]
fn a_canvas_widens_the_window_at_the_game_focal_length() -> io::Result<()> {
    use lycoris_render::view::CanvasExtent;
    let state = recorded_state(0);
    let world = hand_built_world();
    let base_camera = GameCamera::new(&state, ScreenPlacement::default(), &world)?;
    let wide = base_camera.with_canvas(CanvasExtent { x: 2.0, y: 1.0 });
    assert_eq!(wide.screen_scales(), base_camera.screen_scales());
    assert_eq!(wide.near(), base_camera.near());
    assert_eq!(wide.window(), base_camera.window());
    assert_eq!(wide.screen_matrix()?, base_camera.screen_matrix()?);
    let [x0, _, x1, _] = base_camera.window();
    let [cx0, _, cx1, _] = wide.canvas();
    assert!(((cx1 - cx0) - 2.0 * (x1 - x0)).abs() < 1e-3);
    // NDC x halves: the same point lands half as far from the centre.
    let (narrow, broad) = (base_camera.window_projection()?, wide.window_projection()?);
    assert!((broad[0][0] * 2.0 - narrow[0][0]).abs() < 1e-6);
    // No canvas: the planes are the base ones bit for bit.
    assert_eq!(
        format!(
            "{:?}",
            base_camera
                .with_canvas(CanvasExtent::NONE)
                .frustum_planes()?
        ),
        format!("{:?}", base_camera.frustum_planes()?)
    );
    // The side planes open outward; the near plane does not move.
    let (narrow_planes, broad_planes) = (base_camera.frustum_planes()?, wide.frustum_planes()?);
    for axis in 0..3 {
        assert!((narrow_planes.normals[4][axis] - broad_planes.normals[4][axis]).abs() < 1e-5);
    }
    // Planes 1 and 3 are the left and right sides; 0 and 2 the horizontal
    // edges, which a Hor+ canvas leaves where they were.
    assert_ne!(narrow_planes.normals[1], broad_planes.normals[1]);
    assert_ne!(narrow_planes.normals[3], broad_planes.normals[3]);
    Ok(())
}
