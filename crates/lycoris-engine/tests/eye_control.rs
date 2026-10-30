#![allow(clippy::neg_cmp_op_on_partial_ord)]
use lycoris_engine::head_look::eye::{
    EyeControl, EyeDiagnostic, EyeRandom, FULL_U, FULL_V, INPUT_SCALE,
};
use lycoris_engine::head_look::{
    CaptureResolution, ChainJoint, HeadLook, HeadLookCommand, HeadLookOutput, HeadLookRequest,
    LookAttributes, LookLimits, LookTarget, StepInput, flags,
};
use std::io;

const IDENTITY: [f32; 4] = [0., 0., 0., 1.];

/// A `CharaAttrData` carrying only the four head-look fields the solve reads.
fn attr_data(joints: u8, weights: &[f32], axis_z: bool, limits: LookLimits) -> Vec<u8> {
    let mut buffer = vec![0u8; 0x8c];
    buffer[..4].copy_from_slice(b"RCAD");
    buffer[0x0a] = ((joints & 7) << 1) | if axis_z { 0x10 } else { 0 };
    for (index, weight) in weights.iter().enumerate() {
        let at = 0x64 + 4 * index;
        buffer[at..at + 4].copy_from_slice(&weight.to_le_bytes());
    }
    buffer[0x80..0x84].copy_from_slice(&limits.pitch_min.to_le_bytes());
    buffer[0x84..0x88].copy_from_slice(&limits.pitch_max.to_le_bytes());
    buffer[0x88..0x8c].copy_from_slice(&limits.yaw.to_le_bytes());
    buffer
}

/// A generator answering a fixed list of `Random()` words, so a test can pin
/// the *order* of draws without claiming a console stream (D009).
struct ScriptedRandom {
    words: Vec<u32>,
    cursor: usize,
}

impl ScriptedRandom {
    fn new(words: &[u32]) -> Self {
        Self {
            words: words.to_vec(),
            cursor: 0,
        }
    }
}

impl EyeRandom for ScriptedRandom {
    fn draw(&mut self) -> u32 {
        let word = self.words.get(self.cursor).copied().unwrap_or_default();
        self.cursor += 1;
        word
    }
}

#[test]
fn the_two_idle_types_need_random_and_draw_in_order() {
    let mut eye = EyeControl::new();
    eye.bound = true;
    eye.set_eye_move_type(1);
    let (published, diagnostic) = eye.process(None);
    assert!(published);
    assert_eq!(
        diagnostic,
        Some(EyeDiagnostic::AutomaticTypeNeedsRandom { kind: 1 })
    );
    assert_eq!(eye.goal, [0.0, 0.0], "no draw, no new target");

    let mut random = ScriptedRandom::new(&[0, 40, 10]);
    let mut eye = EyeControl::new();
    eye.bound = true;
    eye.set_eye_move_type(1);
    eye.process_move(Some(&mut random));
    assert_eq!(
        eye.goal,
        [
            FULL_U * (-30 + 10) as f32 / INPUT_SCALE,
            FULL_V * (-30 + 40) as f32 / INPUT_SCALE
        ],
        "the first draw is the vertical target"
    );

    let mut random = ScriptedRandom::new(&[10, 20, 1, 0]);
    let mut eye = EyeControl::new();
    eye.bound = true;
    eye.set_eye_move_type(2);
    eye.process_move(Some(&mut random));
    assert_eq!(
        eye.goal,
        [FULL_U * -70.0 / INPUT_SCALE, FULL_V * 60.0 / INPUT_SCALE],
        "first draw is the vertical magnitude, the third negates the horizontal"
    );
}

#[test]
fn a_head_look_tick_publishes_its_gaze_into_the_eye_object() -> io::Result<()> {
    let table = attr_data(
        1,
        &[1.0],
        false,
        LookLimits {
            pitch_min: -0.5,
            pitch_max: 0.1,
            yaw: 0.2,
        },
    );
    let attributes = LookAttributes::from_chara_attr(&table)?;
    let mut state = HeadLook::init_param();
    state.flags = flags::IK_ENABLED | flags::EASE | flags::CAPTURE;
    state.duration = 30.0;
    let mut output = HeadLookOutput::new();
    let chain = [ChainJoint {
        node: 7,
        rotation: IDENTITY,
    }];
    // A capture whose pitch lands outside the RCAD window: the clamp is what
    // makes `raw - target` non-zero, and that residual is what the eyes get.
    state.step(
        &StepInput {
            sync: 1.0,
            attached_clone: false,
            attributes: &attributes,
            capture: CaptureResolution::Resolved {
                look_origin: [0., 0., 0.],
                target: [0., -10., -1.],
                root_yaw: std::f32::consts::PI,
            },
            chain: &chain,
        },
        &mut output,
    )?;
    assert_ne!(output.gaze, [0.0, 0.0], "the clamp produced a residual");
    assert_eq!(state.eye.gaze, output.gaze);

    // And a gaze-typed eye turns that residual into a UV shift on the spot.
    state.eye.bound = true;
    state.eye.set_eye_move_type(3);
    let (published, diagnostic) = state.eye.process(None);
    assert!(published);
    assert_eq!(diagnostic, None);
    assert_ne!(state.eye.goal, [0.0, 0.0], "the eye is aiming somewhere");
    Ok(())
}

#[test]
fn a_finite_capture_spends_its_duration_and_a_continuous_one_does_not() -> io::Result<()> {
    let table = attr_data(
        0,
        &[],
        false,
        LookLimits {
            pitch_min: -1.0,
            pitch_max: 1.0,
            yaw: 1.0,
        },
    );
    let attributes = LookAttributes::from_chara_attr(&table)?;
    let mut output = HeadLookOutput::new();
    fn input<'a>(attributes: &'a LookAttributes) -> StepInput<'a> {
        StepInput {
            sync: 1.0,
            attached_clone: false,
            attributes,
            capture: CaptureResolution::Failed,
            chain: &[],
        }
    }

    let mut finite = HeadLook::init_param();
    finite.apply(&HeadLookCommand {
        pitch_offset: None,
        yaw_offset: None,
        request: HeadLookRequest::Capture {
            target: LookTarget::Vector([1., 2., 3.]),
            postprocess: 1,
            duration: 2.0,
        },
    });
    assert!(!finite.continuous);
    finite.raw = [0.5, 0.25];
    finite.step(&input(&attributes), &mut output)?;
    assert_eq!(finite.duration, 1.0, "one frame of gfSyncCount was spent");
    assert_eq!(
        finite.raw,
        [0.0, 0.0],
        "a resolution failure zeroes while time remains (0x002B3E70)"
    );
    finite.step(&input(&attributes), &mut output)?;
    assert_eq!(finite.duration, 0.0);
    finite.raw = [0.5, 0.25];
    finite.step(&input(&attributes), &mut output)?;
    assert_eq!(
        finite.duration, 0.0,
        "an expired capture spends nothing more"
    );
    assert_eq!(finite.raw, [0.5, 0.25], "and zeroes nothing");

    let mut continuous = HeadLook::init_param();
    continuous.apply(&HeadLookCommand {
        pitch_offset: None,
        yaw_offset: None,
        request: HeadLookRequest::Capture {
            target: LookTarget::Character {
                character: 280,
                variant: 0,
                name: None,
                offset: Default::default(),
            },
            postprocess: 1,
            duration: -1.0,
        },
    });
    assert!(continuous.continuous);
    assert_eq!(continuous.duration, 1.0, "0x002B47A0 stores 1.0");
    for _ in 0..600 {
        continuous.step(&input(&attributes), &mut output)?;
    }
    assert_eq!(
        continuous.duration, 1.0,
        "the continuous bit skips the countdown"
    );
    Ok(())
}
