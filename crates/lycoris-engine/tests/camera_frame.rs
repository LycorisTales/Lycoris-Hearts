use crate::common;

use lycoris_engine::camera_runtime::{
    self as camera, AuthoredLens, CameraFrame, CameraRequest, DisplayMode, TickInput,
};
use lycoris_engine::commands::DecodedCommand;
use lycoris_engine::world::camera::{
    CameraScene, CameraSceneSource, DEFAULT_SCREEN, SceneCameraName, SessionCamera,
};
use std::io;

const MAP6_ANGLE_BITS: u32 = 0x3f15_39d3;
/// `camera-runtime.md` §5's bound for the `fast_sinf`/`tanf` substitution.
const SUBSTITUTION_BOUND: f32 = 1e-6;

use common::decoded_command as command;

#[test]
fn the_system_parameter_the_scripts_branch_on_is_the_live_option() -> io::Result<()> {
    use lycoris_core::GameBuild;
    use lycoris_engine::interpreter::ScriptHost;
    use lycoris_engine::world::{NoAssets, PlaybackPolicy, World, WorldHost};

    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut assets = NoAssets;
    let answer = |world: &mut World, assets: &mut NoAssets| {
        let mut host = WorldHost { world, assets };
        host.system_parameter(0, None)
    };
    if answer(&mut world, &mut assets) != Some(0) {
        return Err(io::Error::other(
            "system parameter 000 must read 0 while the configuration byte's bit 1 is clear",
        ));
    }
    world.set_wide_display(true);
    if answer(&mut world, &mut assets) != Some(1) {
        return Err(io::Error::other(
            "system parameter 000 must follow set config wide display on the live byte, not a seed",
        ));
    }
    world.set_wide_display(false);
    if answer(&mut world, &mut assets) != Some(0) {
        return Err(io::Error::other("the option is live in both directions"));
    }

    let mut host = WorldHost {
        world: &mut world,
        assets: &mut assets,
    };
    assert_eq!(host.system_parameter(0, Some(1)), Some(0));
    assert_eq!(host.system_parameter(0, None), Some(1));
    assert_eq!(host.system_parameter(0, Some(0)), Some(0));
    assert_eq!(host.system_parameter(0, None), Some(0));
    Ok(())
}

/// The one scene camera map 6 answers for `AnimCam01`.
struct Map6AnimCam01;

impl CameraSceneSource for Map6AnimCam01 {
    fn object(&mut self, _: SceneCameraName) -> Option<[f32; 3]> {
        None
    }
    fn lens(&mut self, name: SceneCameraName) -> Option<AuthoredLens> {
        (name.selector == 0 && name.cut == 1 && !name.target).then_some(AuthoredLens {
            angle_260: f32::from_bits(MAP6_ANGLE_BITS),
            field_274: 0.5,
            use_offsets: 0,
            offset_298: 0.0,
            offset_2a8: 0.0,
        })
    }
}

fn shot(commands: &[DecodedCommand], mode: DisplayMode) -> io::Result<CameraFrame> {
    let mut session = SessionCamera::default();
    let mut source = Map6AnimCam01;
    for command in commands {
        let mut diagnostics = Vec::new();
        let requests: Vec<CameraRequest> =
            camera::decode_camera_command(command, &mut diagnostics)?;
        let mut scene = CameraScene {
            source: &mut source,
            screen: DEFAULT_SCREEN,
        };
        for request in requests {
            let _ = session.apply(request, &mut scene, false);
        }
    }
    let input = TickInput {
        display_mode: mode,
        ..TickInput::default()
    };
    session.system.run(&input).map_err(io::Error::other)
}

fn animate(mode: u8, value_bits: u32) -> DecodedCommand {
    command(0x59, mode << 4, &[value_bits, 0])
}

fn cut_prologue(zoom_base_bits: u32) -> Vec<DecodedCommand> {
    vec![
        animate(2, zoom_base_bits),
        command(0x51, 0, &[]),
        command(0x50, 0, &[0x0001_0001]),
    ]
}

fn cut_prologue_widescreen() -> Vec<DecodedCommand> {
    vec![command(0x51, 0, &[]), command(0x50, 0, &[0x0001_0001])]
}

fn transform(words: [u32; 6]) -> DecodedCommand {
    command(0x52, 5, &words)
}

fn close(actual: f32, expected: f32) -> bool {
    if actual.to_bits() == expected.to_bits() {
        return true;
    }
    expected != 0.0 && ((actual - expected) / expected).abs() <= SUBSTITUTION_BOUND
}

fn check(label: &str, actual: f32, expected: f32) -> io::Result<()> {
    if close(actual, expected) {
        return Ok(());
    }
    Err(io::Error::other(format!(
        "{label}: got {actual:?} ({:#010x}), console has {expected:?} ({:#010x})",
        actual.to_bits(),
        expected.to_bits()
    )))
}

fn exact(label: &str, actual: f32, expected_bits: u32) -> io::Result<()> {
    if actual.to_bits() == expected_bits {
        return Ok(());
    }
    Err(io::Error::other(format!(
        "{label}: got {:#010x}, console has {expected_bits:#010x}",
        actual.to_bits()
    )))
}

#[test]
fn the_opening_cut_publishes_the_room_savestates_projection() -> io::Result<()> {
    let mut commands = cut_prologue(0x3f4c_cccd);
    commands.push(animate(3, 0x3f4c_cccd)); // +0x254 = 0.8
    commands.push(animate(4, 0x0000_0000)); // +0x214 = 0
    commands.push(animate(6, 0x3f31_8fbc)); // system+0x08 -> +0x250
    commands.push(animate(7, 0x43f8_0b7a)); // system+0x0C -> +0x244
    commands.push(transform([
        0x4040_0000, // 3.0
        0xc2ba_0000, // -93.0
        0xc3dc_8000, // -441.0
        0x4452_0000, // 840.0
        0xc2c6_0000, // -99.0
        0x428c_0000, // 70.0
    ]));
    let frame = shot(&commands, DisplayMode::FourThree)?;
    exact("+0x260", frame.angle_260, MAP6_ANGLE_BITS)?;
    exact("+0x254", frame.scale_254, 0x3f4c_cccd)?;
    exact("+0x258", frame.scale_258, 0x3f4c_cccd)?;
    check("+0x27C", frame.ratio_27c, f32::from_bits(0x3f84_1040))?; // 1.0317459106445312
    check("+0x278 (sx)", frame.scale_x, f32::from_bits(0x4419_999a))?; // 614.4000244140625
    check(
        "sy = +0x27C * sx",
        frame.scale_y,
        f32::from_bits(0x441e_79e6),
    )?; // 633.9046630859375
    check("+0x298 (near)", frame.near_z, f32::from_bits(0x4219_999a))?; // 38.400001525878906
    Ok(())
}

#[test]
fn the_gesture_cut_publishes_the_char_savestates_projection() -> io::Result<()> {
    let mut commands = cut_prologue(0x3f4c_cccd);
    commands.push(animate(3, 0x3f99_9970)); // +0x254 = 1.1999950408935547
    commands.push(animate(4, 0x0000_0000));
    commands.push(command(0x5a, 3, &[])); // Command_5a: the three 0x5A flags
    commands.push(animate(6, 0x40c0_f5b5));
    commands.push(animate(7, 0x4447_828e));
    commands.push(transform([
        0xc3e2_0000, // -452.0
        0xc315_0000, // -149.0
        0x4315_0000, //  149.0
        0x4190_0000, //   18.0
        0xc2b4_0000, //  -90.0
        0x4445_8000, //  790.0
    ]));
    let frame = shot(&commands, DisplayMode::FourThree)?;
    exact("+0x260", frame.angle_260, MAP6_ANGLE_BITS)?;
    exact("+0x254", frame.scale_254, 0x3f99_9970)?;
    exact("+0x258", frame.scale_258, 0x3f4c_cccd)?;
    // Bit-exact against the console's own words.
    exact("+0x278 (sx)", frame.scale_x, 0x4466_6629)?;
    exact("+0x298 (near)", frame.near_z, 0x4266_6629)?;
    check("+0x27C", frame.ratio_27c, f32::from_bits(0x3f84_1040))?; // 1.0317459106445312
    check(
        "sy = +0x27C * sx",
        frame.scale_y,
        f32::from_bits(0x446d_b69a),
    )?; // 950.8531494140625
    if frame.eye != [-452.0, -149.0, 149.0] {
        return Err(io::Error::other(format!(
            "camera position: got {:?}, console has (-452, -149, 149)",
            frame.eye
        )));
    }
    Ok(())
}

#[test]
fn the_500_5_packet3_cut_publishes_the_console_savestates_projection() -> io::Result<()> {
    let mut commands = cut_prologue(0x3f4c_cccd);
    commands.push(animate(3, 0x3f80_0000)); // +0x254 = 1.0, the script's own word
    commands.push(animate(4, 0x0000_0000)); // +0x214 = 0
    commands.push(command(0x5a, 3, &[]));
    commands.push(animate(6, 0x4020_0000)); // system+0x08 -> +0x250 = 2.5
    commands.push(animate(7, 0x43c8_0000)); // system+0x0C -> +0x244 = 400.0
    commands.push(transform([
        0xc286_0000, //  -67.0
        0xc31e_0000, // -158.0
        0xc3c6_8000, // -397.0
        0x4100_0000, //    8.0
        0xc2da_0000, // -109.0
        0xc2e0_0000, // -112.0
    ]));
    let frame = shot(&commands, DisplayMode::FourThree)?;
    exact("+0x260", frame.angle_260, MAP6_ANGLE_BITS)?;
    exact("+0x254", frame.scale_254, 0x3f80_0000)?;
    exact("+0x258", frame.scale_258, 0x3f4c_cccd)?;
    check("+0x278 (sx)", frame.scale_x, f32::from_bits(0x4440_0000))?; // 768.0
    check("+0x27C", frame.ratio_27c, f32::from_bits(0x3f84_1040))?; // 1.0317459106445312
    check(
        "sy = +0x27C * sx",
        frame.scale_y,
        f32::from_bits(0x4446_1860),
    )?; // 792.380859375
    check("+0x298 (near)", frame.near_z, f32::from_bits(0x4240_0000))?; // 48.0
    if frame.eye != [-67.0, -158.0, -397.0] {
        return Err(io::Error::other(format!(
            "camera position: got {:?}, console has (-67, -158, -397)",
            frame.eye
        )));
    }
    if frame.target != [8.0, -109.0, -112.0] {
        return Err(io::Error::other(format!(
            "camera target: got {:?}, the script's opcode 0x52 carries (8, -109, -112)",
            frame.target
        )));
    }
    // `+0x90`'s third column, the console's own forward axis.
    let delta = [
        frame.target[0] - frame.eye[0],
        frame.target[1] - frame.eye[1],
        frame.target[2] - frame.eye[2],
    ];
    let length = (delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2]).sqrt();
    let console = [0.251_046_8_f32, 0.164_017_24_f32, 0.953_977_9_f32];
    for (axis, expected) in console.iter().enumerate() {
        check(
            &format!("+0x90 column 2 axis {axis}"),
            delta[axis] / length,
            *expected,
        )?;
    }
    Ok(())
}

#[test]
fn select_camera_alone_leaves_the_unit_shot_scale() -> io::Result<()> {
    let mut commands = cut_prologue(0x3f4c_cccd);
    commands.push(transform([
        0x0000_0000,
        0x0000_0000,
        0x0000_0000,
        0x0000_0000,
        0x0000_0000,
        0x4448_0000, // target (0, 0, 800)
    ]));
    let frame = shot(&commands, DisplayMode::FourThree)?;
    exact("+0x254", frame.scale_254, 0x3f80_0000)?;
    check("+0x278 (sx)", frame.scale_x, 768.0)?;
    check("+0x298 (near)", frame.near_z, 48.0)?;
    Ok(())
}

#[test]
fn the_widescreen_arm_is_the_only_thing_that_widens_a_shot() -> io::Result<()> {
    let tail = |commands: &mut Vec<DecodedCommand>| {
        commands.push(animate(3, 0x3f99_9970));
        commands.push(transform([
            0xc3e2_0000,
            0xc315_0000,
            0x4315_0000,
            0x4190_0000,
            0xc2b4_0000,
            0x4445_8000,
        ]));
    };
    let mut commands = cut_prologue(0x3f4c_cccd);
    tail(&mut commands);

    let mut wide_commands = cut_prologue_widescreen();
    tail(&mut wide_commands);
    let four_three = shot(&commands, DisplayMode::FourThree)?;
    let wide = shot(&wide_commands, DisplayMode::SixteenNine)?;
    // The angle and the shot scale are untouched by the option.
    exact("4:3 +0x260", four_three.angle_260, MAP6_ANGLE_BITS)?;
    exact("16:9 +0x260", wide.angle_260, MAP6_ANGLE_BITS)?;
    exact(
        "16:9 +0x254",
        wide.scale_254,
        four_three.scale_254.to_bits(),
    )?;

    let half = f32::from_bits(MAP6_ANGLE_BITS) / 2.0;
    let wide_half = camera::widescreen_half_angle(half);
    let expected_258 =
        camera::WIDESCREEN_ZOOM_BASE * (camera::libm::tanf(half) / camera::libm::tanf(wide_half));
    exact("16:9 +0x258", wide.scale_258, expected_258.to_bits())?;
    // And the arm really does multiply the live base rather than a constant:
    // the same shot with the 4:3 script arm (kind 2 = 0.8) still executed
    // scales by exactly that 0.8.
    let wide_with_base = shot(&commands, DisplayMode::SixteenNine)?;
    exact(
        "16:9 +0x258 with the script's own base",
        wide_with_base.scale_258,
        (0.8f32 * (camera::libm::tanf(half) / camera::libm::tanf(wide_half))).to_bits(),
    )?;
    // and the script's own base is what the 4:3 arm writes, unchanged.
    exact("4:3 +0x258", four_three.scale_258, 0x3f4c_cccd)?;
    exact(
        "16:9 +0x27C",
        wide.ratio_27c,
        camera::widescreen_aspect(four_three.ratio_27c).to_bits(),
    )?;
    // `7 - 16x9 Map312` is the state that proves the sign of this: the wide
    // picture is squeezed, so `+0x258` falls and `+0x27C` rises.
    if !(wide.scale_258 < four_three.scale_258 && wide.ratio_27c > four_three.ratio_27c) {
        return Err(io::Error::other(
            "the widescreen arm must lower +0x258 and raise +0x27C",
        ));
    }
    Ok(())
}

#[test]
fn the_16x9_map312_savestate_camera_words_are_reproduced_bit_for_bit() -> io::Result<()> {
    /// `4 - Map312` and `7 - 16x9 Map312` `camera.fov_260`.
    const LIVE_ANGLE_BITS: u32 = 0x3f30_eca9;
    const LIVE_RATIO_FOUR_THREE: u32 = 0x3f84_1040;
    const LIVE_RATIO_SIXTEEN_NINE: u32 = 0x3fb0_15a9;
    const LIVE_ZOOM_SIXTEEN_NINE: u32 = 0x3f39_aad6;
    const LIVE_SX_FOUR_THREE: u32 = 0x4448_0001;
    const LIVE_SX_SIXTEEN_NINE: u32 = 0x4411_0d77;
    const LIVE_NEAR_FOUR_THREE: u32 = 0x4248_0001;
    const LIVE_NEAR_SIXTEEN_NINE: u32 = 0x4211_0d77;

    // Both states hold `zoom_254 = zoom_258 = 1.0` and that angle; the shot is
    // driven with the script's own kinds rather than by writing fields.
    let mut commands = cut_prologue(0x3f80_0000); // kind 2, zoom base 1.0
    commands.push(animate(3, 0x3f80_0000)); // kind 3, +0x254 = 1.0
    commands.push(animate(5, LIVE_ANGLE_BITS)); // kind 5, +0x260
    commands.push(transform([
        0x0000_0000,
        0x0000_0000,
        0x0000_0000,
        0x0000_0000,
        0x0000_0000,
        0x4448_0000,
    ]));
    let four_three = shot(&commands, DisplayMode::FourThree)?;
    let wide = shot(&commands, DisplayMode::SixteenNine)?;

    exact("4:3 +0x260", four_three.angle_260, LIVE_ANGLE_BITS)?;
    exact("16:9 +0x260", wide.angle_260, LIVE_ANGLE_BITS)?;
    exact("4:3 +0x254", four_three.scale_254, 0x3f80_0000)?;
    exact("16:9 +0x254", wide.scale_254, 0x3f80_0000)?;

    exact("4:3 +0x258", four_three.scale_258, 0x3f80_0000)?;
    exact("16:9 +0x258", wide.scale_258, LIVE_ZOOM_SIXTEEN_NINE)?;
    exact("4:3 +0x27C", four_three.ratio_27c, LIVE_RATIO_FOUR_THREE)?;
    exact("16:9 +0x27C", wide.ratio_27c, LIVE_RATIO_SIXTEEN_NINE)?;

    exact("4:3 +0x278", four_three.scale_x, LIVE_SX_FOUR_THREE)?;
    exact("4:3 +0x298", four_three.near_z, LIVE_NEAR_FOUR_THREE)?;
    for (label, actual, expected) in [
        ("16:9 +0x278", wide.scale_x, LIVE_SX_SIXTEEN_NINE),
        ("16:9 +0x298", wide.near_z, LIVE_NEAR_SIXTEEN_NINE),
    ] {
        let distance = actual.to_bits().abs_diff(expected);
        if distance > 1 {
            return Err(io::Error::other(format!(
                "{label}: got {:#010x}, console has {expected:#010x} ({distance} steps; the stated make camera matrix rounding allowance is one)",
                actual.to_bits()
            )));
        }
    }

    exact(
        "16:9 window x0",
        wide.viewport_290[0],
        four_three.viewport_290[0].to_bits(),
    )?;
    exact(
        "16:9 window x1",
        wide.viewport_2a0[0],
        four_three.viewport_2a0[0].to_bits(),
    )?;
    Ok(())
}

#[test]
fn the_516_01_16x9_savestate_camera_words_are_reproduced_bit_for_bit() -> io::Result<()> {
    const LIVE_ZOOM_BASE: u32 = 0x3f80_0000;
    const LIVE_SCALE_254: u32 = 0x3f4c_cccd;
    const LIVE_ZOOM_258: u32 = 0x3f3b_93f3;
    const LIVE_RATIO_27C: u32 = 0x3fb0_15a9;
    const LIVE_SX: u32 = 0x440c_aef6;
    const LIVE_NEAR: u32 = 0x420c_aef6;

    const BLOCK_RATIO_27C: u32 = 0x3f84_1040;
    const BLOCK_SX: u32 = 0x4470_0001;
    const BLOCK_NEAR: u32 = 0x4270_0001;

    const POSE: [u32; 6] = [
        0x4160_0000,
        0xc302_0000,
        0x43fd_8000,
        0xc180_0000,
        0xc302_0000,
        0x43b8_0000,
    ];

    let mut wide_commands = cut_prologue_widescreen();
    wide_commands.push(animate(3, LIVE_SCALE_254));
    wide_commands.push(transform(POSE));
    let wide = shot(&wide_commands, DisplayMode::SixteenNine)?;

    let mut block_commands = cut_prologue(LIVE_ZOOM_BASE);
    block_commands.push(transform(POSE));
    let block = shot(&block_commands, DisplayMode::FourThree)?;

    exact("16:9 +0x260", wide.angle_260, MAP6_ANGLE_BITS)?;
    exact("16:9 +0x254", wide.scale_254, LIVE_SCALE_254)?;

    exact("16:9 +0x258", wide.scale_258, LIVE_ZOOM_258)?;
    exact("16:9 +0x27C", wide.ratio_27c, LIVE_RATIO_27C)?;
    exact("4:3 +0x260", block.angle_260, MAP6_ANGLE_BITS)?;
    exact("4:3 +0x254", block.scale_254, 0x3f80_0000)?;
    exact("4:3 +0x258", block.scale_258, LIVE_ZOOM_BASE)?;
    exact("4:3 +0x27C", block.ratio_27c, BLOCK_RATIO_27C)?;

    for (label, actual, expected) in [
        ("16:9 +0x278", wide.scale_x, LIVE_SX),
        ("16:9 +0x298", wide.near_z, LIVE_NEAR),
        ("4:3 +0x278", block.scale_x, BLOCK_SX),
        ("4:3 +0x298", block.near_z, BLOCK_NEAR),
    ] {
        let distance = actual.to_bits().abs_diff(expected);
        if distance > 1 {
            return Err(io::Error::other(format!(
                "{label}: got {:#010x}, console has {expected:#010x} ({distance} steps; the stated make camera matrix rounding allowance is one)",
                actual.to_bits()
            )));
        }
    }

    const MAP6_SCALE_254: u32 = 0x3fa6_6666; // 1.3, the cut at trace tick 11
    const MAP6_SX_SIXTEEN_NINE: u32 = 0x4464_9c4f; // 914.4423
    const MAP6_NEAR_SIXTEEN_NINE: u32 = 0x4264_9c4f;
    let mut wide_500_13 = cut_prologue_widescreen();
    wide_500_13.push(animate(3, MAP6_SCALE_254));
    wide_500_13.push(transform(POSE));
    let wide_500_13 = shot(&wide_500_13, DisplayMode::SixteenNine)?;
    exact("500/13 16:9 +0x254", wide_500_13.scale_254, MAP6_SCALE_254)?;
    exact("500/13 16:9 +0x258", wide_500_13.scale_258, LIVE_ZOOM_258)?;
    exact("500/13 16:9 +0x27C", wide_500_13.ratio_27c, LIVE_RATIO_27C)?;
    for (label, actual, expected) in [
        (
            "500/13 16:9 +0x278",
            wide_500_13.scale_x,
            MAP6_SX_SIXTEEN_NINE,
        ),
        (
            "500/13 16:9 +0x298",
            wide_500_13.near_z,
            MAP6_NEAR_SIXTEEN_NINE,
        ),
    ] {
        let distance = actual.to_bits().abs_diff(expected);
        if distance > 1 {
            return Err(io::Error::other(format!(
                "{label}: got {:#010x}, console has {expected:#010x} ({distance} steps; the stated make camera matrix rounding allowance is one)",
                actual.to_bits()
            )));
        }
    }
    // The GS window is the same in both modes and on both maps: 576 x 416 at
    // `+0x290` 1760/1840 and `+0x2A0` 2336/2256, which is what both dumps hold.
    for (label, frame) in [("16:9", &wide), ("4:3", &block)] {
        exact(
            &format!("{label} window x0"),
            frame.viewport_290[0],
            0x44dc_0000,
        )?;
        exact(
            &format!("{label} window y0"),
            frame.viewport_290[1],
            0x44e6_0000,
        )?;
        exact(
            &format!("{label} window x1"),
            frame.viewport_2a0[0],
            0x4512_0000,
        )?;
        exact(
            &format!("{label} window y1"),
            frame.viewport_2a0[1],
            0x450d_0000,
        )?;
    }
    Ok(())
}

/// The chopped aspect chain is written twice — `camera_runtime::system_aspect`
/// and `lycoris_assets::camera::CameraProjectionState::background_defaults`,
/// because `lycoris-assets` cannot depend on this crate — so the two are held
/// together here rather than by comment.
#[test]
fn the_two_system_aspect_transcriptions_agree_bit_for_bit() -> io::Result<()> {
    for (width, height) in [(576_i16, 416_i16), (640, 448), (512, 448), (576, 224)] {
        let engine = camera::system_aspect(width, height);
        let assets =
            lycoris_assets::camera::CameraProjectionState::background_defaults(width, height)
                .ratio_27c;
        if engine.to_bits() != assets.to_bits() {
            return Err(io::Error::other(format!(
                "{width}x{height}: camera_runtime::system_aspect is {:#010x} and                  background_defaults is {:#010x}",
                engine.to_bits(),
                assets.to_bits()
            )));
        }
    }
    // The console's own draw target, and the word ten savestates hold.
    exact("576x416", camera::system_aspect(576, 416), 0x3f84_1040)?;
    Ok(())
}

/// The R5900 truncation helpers, against values whose exact results are known
/// by hand and against the two console words they were written for.
///
/// `camera_runtime::r5900::mul`/`div` claim to return the exact product or
/// quotient truncated toward zero. A truncation that is merely "round to
/// nearest then step down" would be wrong half the time, so the cases below
/// pin both directions: results that are exact (no step), results the host
/// rounds up (one step down) and results the host already rounds down (no
/// step).
#[test]
fn the_r5900_helpers_truncate_toward_zero() -> io::Result<()> {
    use lycoris_engine::camera_runtime::r5900;
    // Exact in `f32`: truncation must not move them.
    for (a, b) in [(2.0_f32, 4.0_f32), (0.5, 0.25), (-4.0, 8.0), (1.0, 1.0)] {
        exact("mul exact", r5900::mul(a, b), (a * b).to_bits())?;
        exact("div exact", r5900::div(a, b), (a / b).to_bits())?;
    }
    // 2/3 is not representable: the host rounds it up, the R5900 keeps it short.
    exact("div 2/3", r5900::div(2.0, 3.0), 0x3f2a_aaaa)?;
    exact("host 2/3", 2.0_f32 / 3.0, 0x3f2a_aaab)?;
    // Zero and sign.
    exact("mul zero", r5900::mul(0.0, 5.0), 0.0_f32.to_bits())?;
    exact("div zero", r5900::div(0.0, 5.0), 0.0_f32.to_bits())?;
    exact("mul sign", r5900::mul(-1.5, 2.0), (-3.0_f32).to_bits())?;

    let scan = camera::SCAN_CORRECTION;
    let chopped = r5900::mul(scan, 416.0);
    let nearest = scan * 416.0;
    if chopped > nearest || nearest.to_bits() - chopped.to_bits() > 1 {
        return Err(io::Error::other(format!(
            "chop {:#010x} must be at most one step below round-to-nearest {:#010x}",
            chopped.to_bits(),
            nearest.to_bits()
        )));
    }
    // Truncation is exactly "the largest representable magnitude not above the
    // exact result": stepping one further would pass it.
    for (a, b) in [(scan, 416.0_f32), (camera::ASPECT_FOUR_THIRDS, 445.714_26)] {
        let q = r5900::mul(a, b);
        if f64::from(q) > f64::from(a) * f64::from(b) {
            return Err(io::Error::other("mul overshot the exact product"));
        }
        let next = f32::from_bits(q.to_bits() + 1);
        if f64::from(next) <= f64::from(a) * f64::from(b) {
            return Err(io::Error::other("mul left a whole step on the table"));
        }
    }
    for (a, b) in [(594.285_7_f32, 576.0_f32), (1.0, 3.0), (288.0, 0.36)] {
        let q = r5900::div(a, b);
        if f64::from(q) > f64::from(a) / f64::from(b) {
            return Err(io::Error::other("div overshot the exact quotient"));
        }
        let next = f32::from_bits(q.to_bits() + 1);
        if f64::from(next) <= f64::from(a) / f64::from(b) {
            return Err(io::Error::other("div left a whole step on the table"));
        }
    }
    // And the two words the helpers exist for.
    exact(
        "576x416 aspect",
        camera::system_aspect(576, 416),
        0x3f84_1040,
    )?;
    exact(
        "16:9 aspect",
        camera::widescreen_aspect(camera::system_aspect(576, 416)),
        0x3fb0_15a9,
    )?;
    exact(
        "16:9 half-angle",
        camera::widescreen_half_angle(f32::from_bits(0x3f30_eca9) / 2.0),
        0x3eeb_e635,
    )?;
    Ok(())
}

#[test]
fn the_option_is_read_every_tick_and_can_change_mid_session() -> io::Result<()> {
    use lycoris_engine::world::camera::DisplayOption;

    let mut session = SessionCamera::default();
    let mut source = Map6AnimCam01;
    let mut commands = cut_prologue(0x3f80_0000);
    // A pose the look-at can actually build: target 800 units down `+z`.
    commands.push(transform([
        0x0000_0000,
        0x0000_0000,
        0x0000_0000,
        0x0000_0000,
        0x0000_0000,
        0x4448_0000,
    ]));
    for command in &commands {
        let mut diagnostics = Vec::new();
        for request in camera::decode_camera_command(command, &mut diagnostics)? {
            let mut scene = CameraScene {
                source: &mut source,
                screen: DEFAULT_SCREEN,
            };
            let _ = session.apply(request, &mut scene, false);
        }
    }

    let flat = DisplayOption::DEFAULT;
    assert_eq!(flat.config_byte, 0x01);
    let wide = flat.with_wide_display(true);
    assert_eq!(
        wide.config_byte, 0x03,
        "the other bits of the byte are kept"
    );
    assert_eq!(wide.with_wide_display(false).config_byte, 0x01);
    assert!(!flat.widescreen() && wide.widescreen());

    let run = |session: &mut SessionCamera, option: DisplayOption| -> io::Result<CameraFrame> {
        let input = session.tick_input_for_option(camera::SYNC_COUNT, option, None, None, None);
        session.system.run(&input).map_err(io::Error::other)
    };

    let first = run(&mut session, flat)?;
    let widened = run(&mut session, wide)?;
    let back = run(&mut session, flat)?;

    // The same object, three ticks, two modes: the wide tick is the wide arm's
    // and the third is bit-identical to the first.
    exact("tick 3 +0x258", back.scale_258, first.scale_258.to_bits())?;
    exact("tick 3 +0x27C", back.ratio_27c, first.ratio_27c.to_bits())?;
    exact("tick 3 +0x278", back.scale_x, first.scale_x.to_bits())?;
    exact("tick 3 +0x298", back.near_z, first.near_z.to_bits())?;
    exact(
        "tick 2 +0x27C",
        widened.ratio_27c,
        camera::widescreen_aspect(first.ratio_27c).to_bits(),
    )?;
    if !(widened.scale_258 < first.scale_258 && widened.scale_x < first.scale_x) {
        return Err(io::Error::other(
            "the mid-session widescreen tick must widen the shot, not merely be presented wider",
        ));
    }

    exact(
        "tick 2 window x0",
        widened.viewport_290[0],
        first.viewport_290[0].to_bits(),
    )?;
    // And the 2-D plane scale follows the same byte.
    assert_eq!(flat.overlay_horizontal_scale().to_bits(), 0x3f80_0000);
    assert_eq!(wide.overlay_horizontal_scale().to_bits(), 0x3f3f_d9a1);
    Ok(())
}
