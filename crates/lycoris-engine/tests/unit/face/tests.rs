use super::*;

fn table(flags: u8) -> Arc<FaceTable> {
    Arc::new(FaceTable {
        blink_base: 120,
        blink_range: 121,
        records: vec![ExpressionRecord {
            flags,
            blink_level: 100,
            unknown_02: 0,
            entries: Vec::new(),
            entry_tails: Vec::new(),
        }],
        unreadable_records: 0,
    })
}

fn control(flags: u8) -> (FaceControl, FastRandom) {
    let mut random = FastRandom::from_seed(1);
    let mut control = FaceControl::default();
    control.init(
        Some(table(flags)),
        &[0, 1, 2, 3, 4],
        TextureOrderFaces::default(),
        &mut random,
    );
    (control, random)
}

struct Voice {
    playing: bool,
    lip: bool,
}

#[test]
fn inadmitted_face_preserves_pending_requests_rng_and_publication() {
    let id = ActorId {
        index: 0,
        generation: 1,
    };
    let (control, random) = control(0x30);
    let mut world = FaceWorld::new(1, false);
    world.controls.push((id, control));
    world.random = random;
    world.run(1., &mut SilentVoice);
    world.route_face(id, 0);
    world.route_blink(id, 1, 0.0);
    world.route_mouth(id, 14, 0, 0);
    let saved = world.clone();
    for _ in 0..12 {
        world.run_admitted(1., &mut SilentVoice, |_| false);
    }
    assert_eq!(world.publication, saved.publication);
    assert_eq!(world.random, saved.random);
    assert_eq!(world.stats, saved.stats);
    let frozen = &world.controls[0].1;
    let before = &saved.controls[0].1;
    assert_eq!(
        (
            frozen.pending,
            frozen.blink_timer,
            frozen.speak_timer,
            frozen.routed_blink,
            frozen.routed_mouth
        ),
        (
            before.pending,
            before.blink_timer,
            before.speak_timer,
            before.routed_blink,
            before.routed_mouth
        )
    );
    let mut uninterrupted = saved;
    uninterrupted.run(1., &mut SilentVoice);
    world.run_admitted(1., &mut SilentVoice, |_| true);
    assert_eq!(world.publication, uninterrupted.publication);
    assert_eq!(world.random, uninterrupted.random);
    assert_eq!(world.stats, uninterrupted.stats);
}
impl FaceVoice for Voice {
    fn is_playing_se(&mut self, _handle: u32) -> bool {
        self.playing
    }
    fn lip_sync(&mut self, _handle: u32) -> bool {
        self.lip
    }
}

/// The default blink is 100 units at 20 per frame, out and back: ten
/// frames of lid, as a capture of the game shows.
#[test]
fn a_default_blink_is_ten_frames() {
    let (mut control, mut random) = control(0x10);
    let mut applied = Vec::new();
    let mut voice = Voice {
        playing: false,
        lip: false,
    };
    control.blink_timer = 0.0;
    let blink_channel = usize::try_from(control.blink_channel).unwrap_or(0);
    let mut frames = 0u32;
    let mut peak = 0.0f32;
    // One Run brings the timer to zero and starts the swing; count until
    // the channel stops moving again.
    for _ in 0..64 {
        applied.clear();
        control.process(1.0, &mut random, &mut voice, &mut applied);
        let channel = control.channels()[blink_channel];
        peak = peak.max(channel.level);
        if control.blinks == 0 {
            continue;
        }

        frames += 1;
        if channel.speed == 0.0 {
            break;
        }
    }
    assert_eq!(control.blinks, 1);
    assert!(
        (peak - 100.0).abs() < 1e-3,
        "the lid should reach the record's own level, got {peak}"
    );
    assert_eq!(frames, 10, "five frames down and five back");
}

#[test]
fn the_mouth_flaps_only_while_the_voice_record_plays() {
    let (mut control, mut random) = control(0x30);
    control.attach_voice(0x1234);
    let mut applied = Vec::new();
    let mut voice = Voice {
        playing: true,
        lip: true,
    };
    for _ in 0..60 {
        applied.clear();
        control.process(1.0, &mut random, &mut voice, &mut applied);
    }
    let during = control.flaps;
    assert!(during >= 4, "sixty voiced frames should flap, got {during}");
    voice.playing = false;
    for _ in 0..120 {
        applied.clear();
        control.process(1.0, &mut random, &mut voice, &mut applied);
    }

    assert!(
        control.flaps <= during + 1,
        "the mouth must stop within one armed flap of the record's release, {during} then {}",
        control.flaps
    );
    assert_eq!(control.flags() & FLAG_VOICE_DRIVEN, 0);
}

fn levels(control: &mut FaceControl, random: &mut FastRandom, channel: usize) -> Vec<f32> {
    let mut applied = Vec::new();
    (0..6)
        .map(|_| {
            applied.clear();
            control.process(1.0, random, &mut SilentVoice, &mut applied);
            control.channels()[channel].level
        })
        .collect()
}

/// Changing expression eases the outgoing channels down at the expression
/// speed, the same way the incoming ones ease up.
#[test]
fn leaving_an_expression_ramps_its_channels_back_down() {
    let record = |entries: Vec<(u8, u8)>| ExpressionRecord {
        flags: 0x30,
        blink_level: 100,
        entries,
        ..ExpressionRecord::default()
    };
    let table = Arc::new(FaceTable {
        blink_base: 120,
        blink_range: 121,
        records: vec![record(Vec::new()), record(vec![(7, 100)])],
        unreadable_records: 0,
    });
    let mut random = FastRandom::from_seed(1);
    let mut control = FaceControl::default();
    control.init(
        Some(table),
        &[0, 1, 4, 6],
        TextureOrderFaces::default(),
        &mut random,
    );
    control.request_face(1);
    assert_eq!(
        levels(&mut control, &mut random, 7),
        [20.0, 40.0, 60.0, 80.0, 100.0, 100.0]
    );
    control.request_face(0);
    assert_eq!(
        levels(&mut control, &mut random, 7),
        [80.0, 60.0, 40.0, 20.0, 0.0, 0.0]
    );
    assert_eq!(control.channels()[7].speed, 0.0);
}

/// Releasing a held blink lets the parked lid open on the next frame: the
/// drop leaves the return speed it already has.
#[test]
fn a_released_held_blink_opens_without_lingering() {
    let (mut control, mut random) = control(0x10);
    let channel = usize::try_from(control.blink_channel).unwrap_or(0);
    control.blink_control(2, 0.0, &mut random);
    assert_eq!(
        levels(&mut control, &mut random, channel),
        [20.0, 40.0, 60.0, 80.0, 100.0, 100.0]
    );
    control.blink_control(7, 0.0, &mut random);
    assert_eq!(
        levels(&mut control, &mut random, channel),
        [80.0, 60.0, 40.0, 20.0, 0.0, 0.0]
    );
}

#[test]
fn blink_modes_four_and_five_pause_and_resume_the_countdown() {
    let (mut control, mut random) = control(0x10);
    control.blink_control(4, 0.0, &mut random);
    let held = control.blink_timer;
    let mut applied = Vec::new();
    let mut voice = Voice {
        playing: false,
        lip: false,
    };
    for _ in 0..30 {
        control.process(1.0, &mut random, &mut voice, &mut applied);
    }
    assert_eq!(control.blink_timer, held, "a paused blink does not count");
    control.blink_control(5, 0.0, &mut random);
    for _ in 0..30 {
        control.process(1.0, &mut random, &mut voice, &mut applied);
    }
    assert!(control.blink_timer < control.blink_base as f32 + 121.0);
    assert_ne!(control.blink_timer, held);
}

#[test]
fn clone_renders_its_source_face_row() {
    let source = ActorId {
        index: 0,
        generation: 1,
    };
    let clone = ActorId {
        index: 1,
        generation: 1,
    };
    let row = FacePresentation {
        actor: source,
        face_number: 0,
        pending_face: 0xFF,
        flags: 0,
        blink_channel: 0,
        speak_mask: 0,
        blink_timer: 0.0,
        speak_timer: 0.0,
        weights: Vec::new(),
        texture_frames: Vec::new(),
    };
    let publication = FacePublication { actors: vec![row] };
    assert_eq!(
        publication
            .for_actor(clone, Some(source))
            .map(|row| row.actor),
        Some(source)
    );
    assert!(publication.for_actor(clone, None).is_none());
    assert_eq!(
        publication.for_actor(source, None).map(|row| row.actor),
        Some(source)
    );
}

/// Script command 0x34 passes 0.5 * the w1 blink byte; the blink control
/// substitutes 20.0 only for 0.
#[test]
fn routed_blink_keeps_the_script_speed() {
    let id = ActorId {
        index: 0,
        generation: 1,
    };
    let (control, random) = control(0x30);
    let mut world = FaceWorld::new(1, false);
    world.controls.push((id, control));
    world.random = random;
    world.route_blink(id, 1, 7.5);
    assert_eq!(world.controls[0].1.blink_speed, 7.5);
    world.route_blink(id, 1, 0.0);
    assert_eq!(world.controls[0].1.blink_speed, BLINK_SPEED_WHEN_ZERO);
}

/// The blink control reduces the fast random seed word with
/// `divu`, an unsigned remainder, and draws even for a zero range. A word
/// with the sign bit set must not be reduced as a negative number.
#[test]
fn blink_interval_takes_the_unsigned_remainder_and_always_draws() {
    let (seed, word) = (0u32..)
        .map(|seed| {
            let mut probe = FastRandom::from_seed(seed);
            (seed, probe.next_bits())
        })
        .find(|&(_, word)| word >= 0x8000_0000 && word % 7 != (word as i32).rem_euclid(7) as u32)
        .unwrap();
    let mut random = FastRandom::from_seed(seed);
    assert_eq!(next_interval(10, 7, &mut random), (10 + word % 7) as f32);

    let mut random = FastRandom::from_seed(seed);
    next_interval(10, 0, &mut random);
    assert_eq!(random.seed(), word);
}

#[test]
fn half_speed_ramp_reverses_at_sixteen_and_finishes_at_thirty_one() {
    let mut c = MorphChannel {
        target_object: Some(ChannelTarget::TextureOrder(0)),
        ..Default::default()
    };
    c.start(-1., 41., f32::from_bits(0x40ae_eeef), 0.);
    for tick in 1..=31 {
        c.process(0.5);
        assert_eq!(c.level == 41., tick == 16);
        assert_eq!(c.speed == 0., tick == 31);
    }
}
