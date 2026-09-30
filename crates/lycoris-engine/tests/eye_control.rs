#![allow(clippy::neg_cmp_op_on_partial_ord)]
use lycoris_engine::head_look::eye::{
    EyeControl, EyeDiagnostic, EyeRandom, FULL_U, FULL_V, GAZE_PITCH_LIMIT, GAZE_RATE,
    GAZE_YAW_LIMIT, INPUT_SCALE, QUADRANT, TEXEL_RECIPROCAL,
};
use lycoris_engine::head_look::{
    CaptureResolution, ChainJoint, EASE_FRAMES, HeadLook, HeadLookCommand, HeadLookOutput,
    HeadLookRequest, LookAttributes, LookLimits, LookTarget, StepInput, flags,
};
use std::io;
use std::path::PathBuf;

const IDENTITY: [f32; 4] = [0., 0., 0., 1.];

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_owned())
}

fn close(actual: f32, expected: f32, tolerance: f32, what: &str) -> io::Result<()> {
    let difference = (actual - expected).abs();
    if !(difference <= tolerance) {
        return Err(invalid(&format!(
            "{what}: {actual:?} is not within {tolerance:?} of {expected:?}"
        )));
    }
    Ok(())
}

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
fn random_range_is_low_plus_an_unsigned_modulo() {
    let mut random = ScriptedRandom::new(&[0, 49, 50, 0xFFFF_FFFF, 7]);
    assert_eq!(random.range(0, 50), 0);
    assert_eq!(random.range(0, 50), 49);
    assert_eq!(random.range(0, 50), 0, "the upper bound is never produced");
    assert_eq!(random.range(-30, 30), -30 + (4_294_967_295u32 % 60) as i32);
    assert_eq!(random.range(4, 4), 4);
    assert_eq!(random.draw(), 7, "an equal-bounds call drew nothing");
}

#[test]
fn set_eye_ball_no_writes_two_bits_and_refuses_four() -> io::Result<()> {
    let mut eye = EyeControl::new();
    eye.set_eye_ball_no(3).map_err(|_| invalid("3 is legal"))?;
    assert_eq!(eye.eyeball_number(), 3);
    assert_eq!(eye.ball_byte & 0x04, 0x04, "the recompute bit is set");
    assert_eq!(
        eye.set_eye_ball_no(4),
        Err(EyeDiagnostic::EyeBallNumberOutOfRange { number: 4 })
    );
    assert_eq!(eye.eyeball_number(), 3, "the refusal wrote nothing");
    Ok(())
}

#[test]
fn the_eyeball_number_selects_a_quadrant_of_the_128_texel_page() -> io::Result<()> {
    assert_eq!(
        QUADRANT * TEXEL_RECIPROCAL,
        0.5,
        "a quadrant is half a page"
    );
    for number in 0..4u8 {
        let mut eye = EyeControl::new();
        eye.bound = true;
        eye.set_eye_ball_no(number)
            .map_err(|_| invalid("0..3 are legal"))?;
        let (published, diagnostic) = eye.process(None);
        assert!(published, "a bound, unhalted eye publishes");
        assert_eq!(diagnostic, None);
        let expected = [
            if number & 1 != 0 { QUADRANT } else { 0.0 } * TEXEL_RECIPROCAL,
            if number & 2 != 0 { QUADRANT } else { 0.0 } * TEXEL_RECIPROCAL,
        ];
        assert_eq!(eye.uv_shift(), expected, "eyeball {number}");
        assert_eq!(eye.ball_byte & 0x04, 0, "the recompute bit is cleared");
    }
    Ok(())
}

#[test]
fn an_unbound_or_halted_eye_publishes_nothing() {
    let mut eye = EyeControl::new();
    let (published, diagnostic) = eye.process(None);
    assert!(!published);
    assert_eq!(diagnostic, Some(EyeDiagnostic::NotBoundToPolygonObject));

    let mut eye = EyeControl::new();
    eye.bound = true;
    eye.halt = 1;
    eye.set_eye_move_type(3);
    eye.gaze = [GAZE_PITCH_LIMIT, GAZE_YAW_LIMIT];
    let (published, _) = eye.process(None);
    assert!(!published);
    assert_eq!(eye.goal, [0.0, 0.0], "the halt returned before ProcessMove");
}

#[test]
fn start_scales_the_goal_and_treats_the_float_as_a_rate() {
    let mut eye = EyeControl::new();
    eye.start([INPUT_SCALE, -INPUT_SCALE], 10.0);
    assert_eq!(eye.goal, [FULL_U, -FULL_V]);

    let mut eye = EyeControl::new();
    eye.goal = [1.0, 2.0];
    eye.start([50.0, 50.0], -1.0);
    assert_eq!(
        eye.goal,
        [1.0, 2.0],
        "a negative rate returns at 0x002C798C"
    );

    let mut eye = EyeControl::new();
    eye.start([INPUT_SCALE, INPUT_SCALE], 0.0);
    assert_eq!(eye.current, [FULL_U, FULL_V], "rate 0 snaps");
    assert_eq!(eye.step, [0.0, 0.0], "the snap programs no travel");
    assert_eq!(eye.ball_byte & 0x04, 0x04);
}

#[test]
fn process_move_walks_to_the_goal_and_snaps() {
    let mut eye = EyeControl::new();
    eye.bound = true;
    // A pure horizontal travel: |dx| = 6, per frame 6 * 50 / 100 = 3.
    eye.start([INPUT_SCALE, 0.0], 50.0);
    assert!((eye.step[0] - 3.0).abs() < 1e-5, "step {:?}", eye.step);
    assert_eq!(eye.step[1], 0.0);
    eye.process(None);
    assert!((eye.current[0] - 3.0).abs() < 1e-5);
    assert!(eye.travelling());
    eye.process(None);
    assert_eq!(eye.current[0], FULL_U, "the second frame arrives exactly");
    assert_eq!(eye.step[0], 0.0, "the arrived lane stops");
    assert!(!eye.travelling());
    assert_eq!(eye.uv_shift(), [FULL_U * TEXEL_RECIPROCAL, 0.0]);
}

#[test]
fn gaze_maps_the_head_look_residual_onto_the_two_lanes() {
    let mut eye = EyeControl::new();
    eye.bound = true;
    eye.set_eye_move_type(3);
    assert_eq!(eye.move_type(), 3);
    eye.gaze = [GAZE_PITCH_LIMIT * 4.0, GAZE_YAW_LIMIT * 4.0];
    eye.process(None);
    assert_eq!(
        eye.goal,
        [FULL_U, -FULL_V],
        "saturated at +30 and +15 degrees"
    );
    assert!(
        (GAZE_PITCH_LIMIT - 15.0f32.to_radians()).abs() < 1e-6
            && (GAZE_YAW_LIMIT - 30.0f32.to_radians()).abs() < 1e-6,
        "the two word constants are 15 and 30 degrees"
    );

    let mut eye = EyeControl::new();
    eye.bound = true;
    eye.set_eye_move_type(3);
    eye.gaze = [-GAZE_PITCH_LIMIT * 0.5, -GAZE_YAW_LIMIT * 0.5];
    eye.process(None);
    assert!((eye.goal[0] + FULL_U * 0.5).abs() < 1e-6, "{:?}", eye.goal);
    assert!((eye.goal[1] - FULL_V * 0.5).abs() < 1e-6, "{:?}", eye.goal);

    assert_eq!(GAZE_RATE, 25.0);
    let first = eye.current[0].abs();
    eye.process(None);
    assert!(
        (eye.current[0].abs() - first - FULL_U * GAZE_RATE / INPUT_SCALE).abs() < 1e-5
            || !eye.travelling(),
        "current {:?}",
        eye.current
    );
}

#[test]
fn the_move_type_byte_saves_and_restores_through_its_high_nibble() {
    let mut eye = EyeControl::new();
    eye.set_eye_move_type(2);
    assert_eq!((eye.move_type(), eye.saved_move_type()), (2, 2));
    eye.set_eye_move_type(3);
    assert_eq!(
        (eye.move_type(), eye.saved_move_type()),
        (3, 2),
        "type 3 does not overwrite the saved type (0x002C8160)"
    );
    eye.set_eye_move_type(1);
    assert_eq!(
        (eye.move_type(), eye.saved_move_type()),
        (3, 1),
        "a request under type 3 is queued into the high nibble (0x002C8188)"
    );
    eye.set_eye_move_type(4);
    assert_eq!(
        (eye.move_type(), eye.saved_move_type()),
        (1, 1),
        "type 4 restores the queued type (0x002C8110)"
    );
    eye.set_eye_move_type(4);
    assert_eq!(
        (eye.move_type(), eye.saved_move_type()),
        (1, 1),
        "type 4 does nothing unless the active type is 3"
    );
}

#[test]
fn manual_starts_a_travel_and_clears_the_move_type() {
    let mut eye = EyeControl::new();
    eye.set_eye_move_type(2);
    eye.set_eye_move_manual([-INPUT_SCALE, INPUT_SCALE], 10.0);
    assert_eq!(eye.move_type(), 0);
    assert_eq!(eye.goal, [-FULL_U, FULL_V]);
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

// ---------------------------------------------------------------------------
// Captured gaze state
// ---------------------------------------------------------------------------

fn word(memory: &[u8], address: usize) -> io::Result<u32> {
    memory
        .get(address..address + 4)
        .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
        .map(u32::from_le_bytes)
        .ok_or_else(|| invalid("address outside EE RAM"))
}

fn live(memory: &[u8], address: usize) -> io::Result<f32> {
    Ok(f32::from_bits(word(memory, address)?))
}

const JACK_OPTION: usize = 0x008D_5F00;
const ADELE_OPTION: usize = 0x0099_0BF0;
const JACK_CHARACTER: u32 = 0x0069_19D0;
const ADELE_CHARACTER: u32 = 0x0069_1BD0;

fn new_reference(state: &str) -> io::Result<PathBuf> {
    crate::common::references::path(&format!("{state}/eeMemory.bin"))
}

#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES"]
fn the_char_reference_has_jack_looking_at_adele_with_gaze_eyes() -> io::Result<()> {
    let path = new_reference("gaze-target")?;

    let memory = std::fs::read(&path)?;
    assert_eq!(word(&memory, JACK_OPTION)?, JACK_CHARACTER);
    assert_eq!(word(&memory, ADELE_OPTION)?, ADELE_CHARACTER);

    // Jack: IK + ease + capture armed.
    assert_eq!(memory.get(JACK_OPTION + 4).copied(), Some(0x07));
    let capture_character =
        u32::from(memory[JACK_OPTION + 0x50]) | u32::from(memory[JACK_OPTION + 0x51]) << 8;
    assert_eq!(capture_character, 280, "the capture's target is Adele");
    assert_eq!(
        word(&memory, JACK_OPTION + 0x58)?,
        ADELE_CHARACTER,
        "and the resolved character pointer is hers"
    );
    close(
        live(&memory, JACK_OPTION + 0x5C)?,
        1.0,
        0.,
        "continuous 1.0",
    )?;
    assert_eq!(
        memory[JACK_OPTION + 0x55] & 0x80,
        0x80,
        "the continuous bit is set (0x002B47A0)"
    );

    for lane in 0..2 {
        assert_eq!(
            word(&memory, JACK_OPTION + 0x10 + 4 * lane)?,
            word(&memory, JACK_OPTION + 0x18 + 4 * lane)?,
            "lane {lane}: no clip"
        );
    }
    assert_ne!(
        live(&memory, JACK_OPTION + 0x20)?,
        0.0,
        "the solve is turning the chain"
    );
    close(live(&memory, JACK_OPTION + 0x320)?, 0.0, 0., "gaze pitch")?;
    close(live(&memory, JACK_OPTION + 0x324)?, 0.0, 0., "gaze yaw")?;

    for option in [JACK_OPTION, ADELE_OPTION] {
        assert_eq!(memory.get(option + 0x330).copied(), Some(1));
        assert_eq!(memory.get(option + 0x331).copied(), Some(1));
        assert_ne!(
            word(&memory, option + 0x2F8 + 0x24)?,
            0,
            "eye control is bound to a polygon object"
        );
        // Neither eye has travelled, so both publish a zero UV shift.
        close(live(&memory, option + 0x2F8 + 0x18)?, 0.0, 0., "shift u")?;
        close(live(&memory, option + 0x2F8 + 0x1C)?, 0.0, 0., "shift v")?;
    }
    assert_eq!(
        memory[JACK_OPTION + 0x2F8 + 0x21] & 0x0F,
        3,
        "Jack's eyes are on EyeMoveType_Gaze"
    );
    assert_eq!(memory[JACK_OPTION + 0x2F8 + 0x22] & 0x03, 0, "eyeball 0");
    assert_eq!(memory[JACK_OPTION + 0x2F8 + 0x20], 0, "not halted");

    // Adele: ease + IK, no capture, and her ease is decaying back to zero.
    assert_eq!(memory.get(ADELE_OPTION + 4).copied(), Some(0x03));
    close(live(&memory, ADELE_OPTION + 0x5C)?, 0.0, 0., "no capture")?;
    close(live(&memory, ADELE_OPTION + 0x10)?, 0.0, 0., "raw pitch")?;
    assert_ne!(
        live(&memory, ADELE_OPTION + 0x20)?,
        0.0,
        "her current pair is still unwinding"
    );
    Ok(())
}

/// In the `Room` state — the fireplace close-up — the roles are reversed:
/// Jack's option is idle and **Adele holds exactly -10° of pitch** with her
/// ease frozen at fourteen fifteenths, the strict `count < 15.0` gate.
#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES"]
fn the_room_reference_holds_adeles_ten_degree_head_angle() -> io::Result<()> {
    let path = new_reference("gaze-idle")?;

    let memory = std::fs::read(&path)?;
    assert_eq!(memory.get(JACK_OPTION + 4).copied(), Some(0x03));
    for lane in 0..4 {
        assert_eq!(
            word(&memory, JACK_OPTION + 0x10 + 4 * lane)?,
            0,
            "Jack's option is idle in the Room state"
        );
    }
    let pitch = live(&memory, ADELE_OPTION + 0x10)?;
    close(pitch, -10.0f32.to_radians(), 1e-6, "Adele's held pitch")?;
    assert_eq!(
        word(&memory, ADELE_OPTION + 0x10)?,
        word(&memory, ADELE_OPTION + 0x18)?,
        "raw == target"
    );
    close(
        live(&memory, ADELE_OPTION + 0x20)?,
        pitch * 14.0 / EASE_FRAMES,
        1e-6,
        "the ease is frozen at fourteen fifteenths",
    )?;
    close(live(&memory, ADELE_OPTION + 0x14)?, 0.0, 0., "no yaw")?;
    close(live(&memory, ADELE_OPTION + 0x5C)?, 0.0, 0., "no capture")?;
    Ok(())
}
