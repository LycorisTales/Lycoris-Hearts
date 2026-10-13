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
    world.route_blink(id, 1);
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

#[test]
fn a_morph_id_binds_one_channel_past_it() {
    let (control, _) = control(0x30);
    assert!(control.channels()[0].target_object.is_none());
    assert_eq!(
        control.channels()[1].target_object,
        Some(ChannelTarget::Morph(0))
    );
    assert_eq!(
        control.channels()[5].target_object,
        Some(ChannelTarget::Morph(4))
    );
    assert!(control.bound());
}

#[test]
fn the_speaking_mask_is_filtered_against_bound_channels() {
    let (mut control, _) = control(0x30);
    // Channels 1 and 2 are bound by ids 0 and 1; 9 is not.
    control.set_speaking_use_channel(0b10_0000_0110);
    assert_eq!(control.speak_mask, 0b110);
    assert_eq!(control.speak_count, 2);
}

/// The default blink is 100 units at 20 per frame, out and back: ten
/// frames of lid, which is what the legacy viewer measured off the
/// console's own capture.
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
fn an_expression_that_forbids_blinking_never_blinks() {
    let (mut control, mut random) = control(0x20);
    let mut applied = Vec::new();
    let mut voice = Voice {
        playing: false,
        lip: false,
    };
    control.blink_timer = 0.0;
    for _ in 0..600 {
        control.process(1.0, &mut random, &mut voice, &mut applied);
    }
    assert_eq!(control.blinks, 0);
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

#[test]
fn mouth_kind_thirteen_prohibits_speaking_and_twelve_restores_it() {
    let (mut control, mut random) = control(0x30);
    control.attach_voice(1);
    let mut applied = Vec::new();
    let mut voice = Voice {
        playing: true,
        lip: true,
    };
    control.mouth_control(13, 0xFF, 0xFF);
    for _ in 0..60 {
        control.process(1.0, &mut random, &mut voice, &mut applied);
    }
    assert_eq!(control.flaps, 0);
    control.mouth_control(12, 0xFF, 0xFF);
    for _ in 0..60 {
        control.process(1.0, &mut random, &mut voice, &mut applied);
    }
    assert!(control.flaps > 0);
}

#[test]
fn the_mouth_tail_uses_ff_as_the_sentinel() {
    let (mut control, _) = control(0x30);
    control.mouth_control(0, 20, 0xFF);
    assert_eq!(control.flap_base, 20);
    assert_eq!(control.flap_range, DEFAULT_FLAP_RANGE);
    control.mouth_control(0, 0xFF, 7);
    assert_eq!(control.flap_base, 20);
    assert_eq!(control.flap_range, 7);
}

#[test]
fn a_held_mouth_shape_is_released_by_kind_zero() {
    let (mut control, _) = control(0x30);
    control.mouth_control(2, 0xFF, 0xFF);
    assert_eq!(control.channels()[2].hold, HOLD_FOREVER);
    assert_eq!(control.channels()[2].target, MOUTH_HOLD_LEVEL);
    control.mouth_control(0, 0xFF, 0xFF);
    assert_eq!(control.channels()[2].hold, 0.0);
}

#[test]
fn blink_mode_seven_releases_a_parked_infinite_hold() {
    let (mut control, mut random) = control(0x10);
    let mut applied = Vec::new();
    let mut voice = Voice {
        playing: false,
        lip: false,
    };

    control.blink_control(2, 0.0, &mut random);
    for _ in 0..7 {
        control.process(1.0, &mut random, &mut voice, &mut applied);
    }
    assert_eq!(control.channels()[5].level, 100.0);
    assert_eq!(control.channels()[5].hold, HOLD_FOREVER);

    control.blink_control(7, 0.0, &mut random);
    for _ in 0..6 {
        control.process(1.0, &mut random, &mut voice, &mut applied);
    }
    assert_eq!(control.channels()[5].hold, 0.0);
    assert_eq!(control.channels()[5].level, 0.0);
    assert_eq!(control.channels()[5].speed, 0.0);
}

#[test]
fn blink_control_substitutes_twenty_for_a_zero_speed() {
    let (mut control, mut random) = control(0x30);
    control.blink_speed = 0.0;
    control.blink_control(99, 0.0, &mut random);
    assert_eq!(control.blink_speed, BLINK_SPEED_WHEN_ZERO);
    control.blink_control(99, 4.0, &mut random);
    assert_eq!(control.blink_speed, 4.0);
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
fn a_requested_face_is_consumed_once() {
    let (mut control, mut random) = control(0x30);
    let mut applied = Vec::new();
    let mut voice = Voice {
        playing: false,
        lip: false,
    };
    control.request_face(0);
    control.process(1.0, &mut random, &mut voice, &mut applied);
    assert_eq!(control.pending_face(), FACE_NONE);
    assert_eq!(control.current_face(), 0);
}

/// A channel with no bound object never starts and never publishes.
#[test]
fn an_unbound_channel_publishes_nothing() {
    let mut channel = MorphChannel::default();
    channel.start(0.0, 100.0, 20.0, 0.0);
    assert_eq!(channel.speed, 0.0);
    assert_eq!(channel.process(1.0), None);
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
