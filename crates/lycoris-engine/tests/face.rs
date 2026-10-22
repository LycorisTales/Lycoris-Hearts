use lycoris_core::GameBuild;
use lycoris_engine::{
    actors::{ActorId, ActorStore, CreateOutcome, FaceState},
    face::{
        DEFAULT_BLINK_CHANNEL, FaceControl, FaceFacts, FaceTable, FaceVoice, FaceWorld,
        SilentVoice, TextureOrderFaces,
    },
    particles::random::{FastRandom, ParticleRandom},
    world::{PlaybackPolicy, World},
};
use std::{io, sync::Arc};

fn invalid(message: &str) -> io::Error {
    io::Error::other(message.to_owned())
}

/// The project denies `expect`/`unwrap`, so a test that needs a value out of
/// an `Option` says why it expected one instead.
fn need<T>(value: Option<T>, what: &str) -> io::Result<T> {
    value.ok_or_else(|| invalid(what))
}

type RecordSpec<'a> = (u8, u8, &'a [(u8, u8)]);

fn chrfm(base: u16, range: u16, records: &[RecordSpec<'_>]) -> Vec<u8> {
    let mut header = Vec::new();
    header.extend_from_slice(&base.to_le_bytes());
    header.extend_from_slice(&range.to_le_bytes());
    header.extend_from_slice(&(records.len() as u32).to_le_bytes());
    let table_bytes = 8 + records.len() * 4;
    let mut offsets = Vec::new();
    let mut payload = Vec::new();
    for (flags, blink_level, entries) in records {
        offsets.push((table_bytes + payload.len()) as u32);
        payload.push(*flags);
        payload.push(*blink_level);
        payload.push(0);
        payload.push(entries.len() as u8);
        for (channel, level) in *entries {
            payload.extend_from_slice(&[*channel, *level, 0, 0]);
        }
    }
    for offset in offsets {
        header.extend_from_slice(&offset.to_le_bytes());
    }
    header.extend_from_slice(&payload);
    header
}

struct Voice {
    playing: bool,
    lip: bool,
}
impl FaceVoice for Voice {
    fn is_playing_se(&mut self, _handle: u32) -> bool {
        self.playing
    }
    fn lip_sync(&mut self, _handle: u32) -> bool {
        self.lip
    }
}

const ACTOR: ActorId = ActorId {
    index: 3,
    generation: 1,
};

fn facts(table: FaceTable, ids: &[u32]) -> FaceFacts {
    FaceFacts {
        table: Some(Arc::new(table)),
        morph_ids: ids.to_vec(),
        texture_order: TextureOrderFaces::default(),
    }
}

#[test]
fn face_and_particles_advance_one_fast_random_word_in_task_order() -> io::Result<()> {
    let table = FaceTable::decode(&chrfm(120, 121, &[(0x30, 100, &[])]))?;
    let mut face = FaceWorld::new(5, true);
    let mut expected = FastRandom::from_seed(5);
    let _ = expected.next_bits();
    assert!(face.initialise(ACTOR, &facts(table, &[0, 1, 2, 4])));
    assert_eq!(face.fast_random_state(), expected);

    let mut particles = ParticleRandom::new(99, 7);
    particles.set_fast_state(face.fast_random_state());
    assert_eq!(particles.unit(), expected.next_unit());
    assert_eq!(particles.parts().0, expected);
    assert_eq!(particles.counts().fast, 1);

    face.set_fast_random_state(particles.parts().0);
    face.blink_control(Some(ACTOR), 4, 0.0);
    let _ = expected.next_bits();
    assert_eq!(face.fast_random_state(), expected);
    particles.set_fast_state(face.fast_random_state());
    assert_eq!(particles.parts().0, expected);
    assert_eq!(particles.counts().fast, 1, "face draw is not particle work");
    Ok(())
}

#[test]
fn checkpoint_restore_recovers_the_shared_fast_random_word() -> io::Result<()> {
    let policy = PlaybackPolicy {
        particle_fast_seed: 17,
        ..PlaybackPolicy::default()
    };
    let mut world = World::new(GameBuild::Usa, policy);
    let mut state = FastRandom::from_seed(17);
    let _ = state.next_bits();
    let _ = state.next_bits();
    world.faces.set_fast_random_state(state);
    world.particles.random_mut().set_fast_state(state);
    let checkpoint = lycoris_engine::checkpoint::WorldState::capture(&world);

    let changed = FastRandom::from_seed(0xdead_beef);
    world.faces.set_fast_random_state(changed);
    world.particles.random_mut().set_fast_state(changed);
    checkpoint.restore(&mut world)?;
    assert_eq!(world.faces.fast_random_state(), state);
    assert_eq!(world.particles.random().parts().0, state);
    Ok(())
}

#[test]
fn a_blink_publishes_a_hundred_and_returns_to_zero() -> io::Result<()> {
    let table = FaceTable::decode(&chrfm(1, 0, &[(0x10, 100, &[])]))?;
    let mut world = FaceWorld::new(7, true);
    world.initialise(ACTOR, &facts(table, &[0, 1, 2, 3, 4]));
    let mut levels = Vec::new();
    for _ in 0..40 {
        world.run(1.0, &mut SilentVoice);
        let row = need(
            world.publication().actors.first(),
            "the bound actor publishes a row",
        )?;
        let level = row
            .weights
            .iter()
            .find(|weight| u32::from(weight.channel) == DEFAULT_BLINK_CHANNEL)
            .map_or(0.0, |weight| weight.weight);
        levels.push(level);
        if levels.len() > 12 && level == 0.0 && levels.iter().any(|value| *value > 0.0) {
            break;
        }
    }
    let moving: Vec<f32> = levels
        .iter()
        .copied()
        .skip_while(|level| *level == 0.0)
        .take_while(|level| *level != 0.0)
        .collect();
    assert_eq!(
        moving,
        vec![20.0, 40.0, 60.0, 80.0, 100.0, 80.0, 60.0, 40.0, 20.0],
        "20 units a frame to 100 and back; the tenth frame is the zero the \
         channel stops on"
    );
    assert!(
        world.stats.blinks >= 1,
        "the one-frame interval this table authors fires at least once"
    );
    Ok(())
}

#[test]
fn the_mouth_moves_over_the_voice_span_and_not_outside_it() -> io::Result<()> {
    let table = FaceTable::decode(&chrfm(600, 0, &[(0x20, 100, &[])]))?;
    let mut world = FaceWorld::new(11, true);
    world.initialise(ACTOR, &facts(table, &[0, 1, 2]));
    let mut voice = Voice {
        playing: false,
        lip: false,
    };

    for _ in 0..60 {
        world.run(1.0, &mut voice);
    }
    assert_eq!(world.stats.flaps, 0, "no voice, no mouth");
    world.with(Some(ACTOR), |face| face.attach_voice(0x4321));
    voice.playing = true;
    voice.lip = true;
    let mut moved = 0;
    for _ in 0..120 {
        world.run(1.0, &mut voice);
        if world
            .publication()
            .actors
            .first()
            .is_some_and(|row| row.weights.iter().any(|weight| weight.weight > 0.0))
        {
            moved += 1;
        }
    }
    let during = world.stats.flaps;

    assert!(during >= 5, "120 voiced Runs should flap, got {during}");
    assert!(moved > 40, "the mouth should be open on many of them");
    voice.playing = false;
    voice.lip = false;
    for _ in 0..240 {
        world.run(1.0, &mut voice);
    }
    assert!(
        world.stats.flaps <= during + 1,
        "the mouth stops within the one flap already armed: {during} then {}",
        world.stats.flaps
    );
    let quiet = need(world.publication().actors.first(), "one row")?
        .weights
        .iter()
        .all(|weight| weight.weight == 0.0);
    assert!(quiet, "every channel returns to its source and stops");
    Ok(())
}

#[test]
fn command_34_zero_mouth_interval_is_a_voice_driven_two_run_pulse() -> io::Result<()> {
    let table = FaceTable::decode(&chrfm(600, 0, &[(0x30, 100, &[])]))?;
    let package = facts(table, &[0, 1, 2]);

    let mut inactive = FaceWorld::new(5, true);
    inactive.initialise(ACTOR, &package);
    // Kind 15 selects channel 1 without enabling the free-running bit.
    assert!(inactive.route_mouth(ACTOR, 15, 0, 0));
    assert_eq!(
        inactive.get(ACTOR).map(FaceControl::speaking_cycle),
        Some((0, 0))
    );
    assert!(inactive.route_mouth(ACTOR, 15, 0xFF, 0xFF));
    assert_eq!(
        inactive.get(ACTOR).map(FaceControl::speaking_cycle),
        Some((0, 0)),
        "only 0xFF leaves each interval byte unchanged"
    );
    for _ in 0..3 {
        inactive.run(1.0, &mut SilentVoice);
    }
    assert_eq!(inactive.stats.flaps, 0, "no voice, no free-running flap");

    let mut active = FaceWorld::new(5, true);
    active.initialise(ACTOR, &package);
    assert!(!active.apply_actor_requests(
        ACTOR,
        FaceState {
            mouth: Some((15, 0, 0)),
            ..FaceState::default()
        }
    ));
    assert_eq!(
        active.get(ACTOR).map(FaceControl::speaking_cycle),
        Some((0, 0)),
        "the retained/checkpointable request preserves parameter 3"
    );
    active.with(Some(ACTOR), |face| face.attach_voice(0x1234));
    let mut voice = Voice {
        playing: true,
        lip: true,
    };

    active.run(1.0, &mut voice);
    let first = need(
        active
            .get(ACTOR)
            .and_then(|face| face.channels().get(1))
            .copied(),
        "channel 1 after the first zero-interval Run",
    )?;
    assert_eq!(first.level, first.target, "Run 1 reaches the target");
    assert_eq!(first.speed, -f32::MAX, "Run 1 reverses EE +FLT_MAX");
    assert_eq!(active.stats.flaps, 1);

    active.run(1.0, &mut voice);
    let second = need(
        active
            .get(ACTOR)
            .and_then(|face| face.channels().get(1))
            .copied(),
        "channel 1 after the second zero-interval Run",
    )?;
    assert_eq!(second.level, second.source, "Run 2 reaches the source");
    assert_eq!(second.speed, 0.0, "Run 2 completes the pulse");
    assert_eq!(active.stats.flaps, 1, "a busy channel is not restarted");

    active.run(1.0, &mut voice);
    let third = need(
        active
            .get(ACTOR)
            .and_then(|face| face.channels().get(1))
            .copied(),
        "channel 1 after the repeated zero-interval pulse",
    )?;
    assert_eq!(third.level, third.target, "Run 3 starts the next pulse");
    assert_eq!(third.speed, -f32::MAX);
    assert_eq!(active.stats.flaps, 2);

    let mut ordinary = FaceWorld::new(5, true);
    ordinary.initialise(ACTOR, &package);
    assert!(ordinary.route_mouth(ACTOR, 15, 4, 0));
    ordinary.with(Some(ACTOR), |face| face.attach_voice(0x1234));
    ordinary.run(1.0, &mut voice);
    let finite = need(
        ordinary
            .get(ACTOR)
            .and_then(|face| face.channels().get(1))
            .copied(),
        "channel 1 after an ordinary non-zero interval",
    )?;
    assert!(finite.speed.is_finite());
    assert_ne!(finite.speed.abs(), f32::MAX);
    assert!(
        finite.level < finite.target,
        "the ordinary ramp is unchanged"
    );
    Ok(())
}

#[test]
fn model_reattach_rebuilds_face_and_clears_the_eye_control() -> io::Result<()> {
    let mut actors = ActorStore::new();
    let id = match actors.create(280, 0, None, 0)? {
        CreateOutcome::Created(id) => id,
        other => {
            return Err(io::Error::other(format!(
                "actor creation returned {other:?}"
            )));
        }
    };
    let actor = actors
        .get_mut(id)
        .ok_or_else(|| io::Error::other("created actor is absent"))?;
    actor.face = FaceState {
        eyeball: Some(3),
        eye_move_type: Some(3),
        eye_manual: Some([8.0, -4.0, 2.0]),
        blink: Some(2),
        mouth: Some((3, 9, 0xFF)),
        face_number: Some(13),
        emotion: Some(7),
        eye_move_raw: Some(9),
    };
    actor.head_look.eye.set_eye_move_manual([8.0, -4.0], 2.0);
    let retained_step = actor.head_look.eye.step;
    actor.reset_model_face();
    assert_eq!(actor.face, FaceState::default());
    assert_eq!(
        actor.head_look.eye,
        lycoris_engine::head_look::eye::EyeControl {
            step: retained_step,
            ..lycoris_engine::head_look::eye::EyeControl::new()
        }
    );

    let table = FaceTable::decode(&chrfm(
        600,
        0,
        &[(0x30, 100, &[]), (0x30, 100, &[(5, 100)])],
    ))?;
    let package = facts(table, &[0, 1, 2, 3, 4]);
    let mut faces = FaceWorld::new(5, true);
    assert!(faces.initialise(id, &package));
    assert!(faces.route_face(id, 1));
    faces.blink_control(Some(id), 2, 0.0);
    faces.run(1.0, &mut SilentVoice);
    assert_eq!(faces.get(id).map(FaceControl::current_face), Some(1));
    faces.detach_model(id);
    assert!(!faces.has(id));
    assert!(faces.initialise(id, &package));
    let fresh = faces
        .get(id)
        .ok_or_else(|| io::Error::other("reattached face is absent"))?;
    assert_eq!(fresh.current_face(), 0);
    assert_eq!(fresh.pending_face(), 0xFF);
    assert_eq!(fresh.flags() & 0x04, 0, "held-blink flag was cleared");
    Ok(())
}

// ---------------------------------------------------------------------------
// The expression row, the bind scope and the flap that composes with it
// ---------------------------------------------------------------------------

#[test]
fn the_flap_composes_with_the_held_expression() -> io::Result<()> {
    let table = FaceTable::decode(&chrfm(
        120,
        121,
        &[(0x30, 100, &[]), (0x78, 100, &[(9, 100)])],
    ))?;
    let mut random = FastRandom::from_seed(1);
    let mut control = FaceControl::default();
    control.init(
        Some(Arc::new(table)),
        &[0, 1, 2, 3, 4, 6, 7, 8, 9],
        TextureOrderFaces::default(),
        &mut random,
    );

    control.request_face(1);
    let mut applied = Vec::new();
    let mut silent = SilentVoice;
    // Let the expression settle first, exactly as it has by tick 1500 of
    // `500/13`: the ramp started at tick 1091 and reached its level long
    // before the line is spoken.
    for _ in 0..32 {
        applied.clear();
        control.process(1.0, &mut random, &mut silent, &mut applied);
    }
    control.attach_voice(7);
    let mut voice = Voice {
        playing: true,
        lip: true,
    };
    let mut both = None;
    for _ in 0..64 {
        applied.clear();
        control.process(1.0, &mut random, &mut voice, &mut applied);
        let published = control.published();
        let expression = published
            .iter()
            .find(|row| row.channel == 9)
            .map(|row| row.weight);
        let mouth = published
            .iter()
            .find(|row| row.channel == 1 || row.channel == 2)
            .map(|row| (row.morph_id, row.weight));
        if let (Some(expression), Some(mouth)) = (expression, mouth)
            && mouth.1 > 0.0
        {
            both = Some((expression, mouth));
            break;
        }
    }
    let (expression, mouth) = need(both, "a Run with both the expression and a flap")?;
    assert_eq!(expression, 100.0, "the held expression is not disturbed");
    assert!(
        mouth.0 == 0 || mouth.0 == 1,
        "the flap is on a speaking channel's morph, got {mouth:?}"
    );
    assert!(mouth.1 > 0.0);
    Ok(())
}
