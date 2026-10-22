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

use common::decoded_command as command;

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
