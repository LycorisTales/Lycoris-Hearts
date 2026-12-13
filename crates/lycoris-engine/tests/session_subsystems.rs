use crate::common;
use common::command;
use common::evd;
use common::selector;

use lycoris_core::{GameBuild, Tick};
use lycoris_engine::{
    actors::ActorStore,
    checkpoint::SessionCheckpoint,
    commands::table::CommandFamily,
    face::FaceFacts,
    flags::EventFlags,
    head_look::{LookAttributes, LookLimits},
    message::{AttachMode, MessageAsset},
    rng::EngineRandom,
    session::{PlaybackSession, RUN_ORDER, RunPhase, TickSnapshot},
    world::{EventAssets, LookFacts, PlaybackPolicy, World, family_index},
};
use std::{io, sync::Arc};

fn create(id: u16, variant: u8) -> Vec<u32> {
    let mut words = command(0x20, 0x01, &[selector(id, variant), 1, 0x0001_0101]);
    words[0] |= 1 << 31;
    words.extend(command(0x22, 1, &[selector(id, variant)]));
    words
}

// ------------------------------------------------------------ RMF fixtures --

/// `packet+0x00` glyph count, the `+0x04` speaker table, then the stream.
fn packet_bytes(glyph_count: u32, speakers: &[(u16, u16)], stream: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&glyph_count.to_le_bytes());
    out.extend_from_slice(&(speakers.len() as u32).to_le_bytes());
    for (character, variant) in speakers {
        out.extend_from_slice(&character.to_le_bytes());
        out.extend_from_slice(&variant.to_le_bytes());
    }
    out.extend_from_slice(stream);
    out
}

fn sentence(flags: u16, glyphs: u16) -> Vec<u8> {
    let mut out = vec![0x0f, 0x25];
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&glyphs.to_le_bytes());
    out
}
fn speaker_record(selector: u16, mode: u16) -> Vec<u8> {
    let mut out = vec![0x0e, 0x20];
    out.extend_from_slice(&selector.to_le_bytes());
    out.extend_from_slice(&mode.to_le_bytes());
    out
}
fn speed(value: u16) -> Vec<u8> {
    let mut out = vec![0x07, 0x10];
    out.extend_from_slice(&value.to_le_bytes());
    out
}

fn wait(duration: u16, flags: u16) -> Vec<u8> {
    let mut out = vec![0x0f, 0x20];
    out.extend_from_slice(&duration.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out
}
fn glyph(word: u16) -> Vec<u8> {
    word.to_le_bytes().to_vec()
}
const END: [u8; 2] = [0x00, 0x00];

/// A packet shaped like `500/13`'s packet 3: one speaker — roster record 280 —
/// one page, a few glyphs and the `0F 20 3c 00 03 00` dwell.
fn dialogue_packet() -> Vec<u8> {
    packet_bytes(
        3,
        &[(280, 0)],
        &[
            sentence(0, 3),
            speaker_record(1, 1),
            speed(0x0300),
            glyph(0x0060),
            glyph(0x0061),
            glyph(0x0062),
            wait(60, 3),
            END.to_vec(),
        ]
        .concat(),
    )
}

fn resource_for_packet(packet: u16, bytes: &[u8]) -> Arc<[u8]> {
    let count = usize::from(packet) + 1;
    let packet_at = 0x18 + count * 4;
    let mut rmf = vec![0_u8; packet_at];
    rmf[..4].copy_from_slice(b"RMF1");
    rmf[0x10..0x14].copy_from_slice(&(count as u32).to_le_bytes());
    for index in 0..count {
        let offset = if index == usize::from(packet) {
            packet_at as u32
        } else {
            u32::MAX
        };
        let at = 0x18 + index * 4;
        rmf[at..at + 4].copy_from_slice(&offset.to_le_bytes());
    }
    rmf.extend_from_slice(bytes);
    Arc::from(rmf)
}

// ------------------------------------------------------------- the provider --

/// A provider that answers the four lookups this file needs and nothing else,
/// so every other gap is still a named diagnostic.
#[derive(Default)]
struct TestAssets {
    packet: Option<Vec<u8>>,
    face: Option<FaceFacts>,
    scene: Option<[f32; 3]>,
    look: Option<LookFacts>,
    packet_requests: Vec<(u8, i32, u32, u16)>,
}

impl EventAssets for TestAssets {
    fn package_facts(
        &mut self,
        _: lycoris_core::DiskIndex,
    ) -> io::Result<Option<lycoris_engine::world::PackageFacts>> {
        Ok(Some(lycoris_engine::world::PackageFacts {
            present: true,
            // These synthetic packages deliberately exercise the
            // Option-owned head-look/Eye/face commands (RCAD+09 bit4).
            attributes: lycoris_engine::actors::AttributeFacts {
                option_class: true,
                ..Default::default()
            },
            ..Default::default()
        }))
    }

    fn face_facts(
        &mut self,
        _disk: lycoris_core::DiskIndex,
        _selector: Option<u8>,
    ) -> io::Result<Option<FaceFacts>> {
        Ok(self.face.clone())
    }

    fn look_facts(&mut self, _disk: lycoris_core::DiskIndex) -> io::Result<Option<LookFacts>> {
        Ok(self.look)
    }

    fn camera_scene_object(
        &mut self,
        _map: Option<u32>,
        _selector: u8,
        _cut: u32,
        _target: bool,
        _frame: f32,
    ) -> io::Result<Option<[f32; 3]>> {
        Ok(self.scene)
    }

    fn message_packet(
        &mut self,
        mode: AttachMode,
        file: i32,
        script: u32,
        _map: Option<u32>,
        _character: (u16, u16),
        packet: u16,
    ) -> io::Result<Option<Arc<[u8]>>> {
        self.packet_requests
            .push((mode.file_slot() as u8, file, script, packet));
        Ok(self
            .packet
            .as_ref()
            .map(|bytes| Arc::from(bytes.as_slice())))
    }

    fn message_asset(
        &mut self,
        mode: AttachMode,
        file: i32,
        script: u32,
        map: Option<u32>,
        character: (u16, u16),
        packet: u16,
    ) -> io::Result<Option<MessageAsset>> {
        let Some(packet_bytes) = self.message_packet(mode, file, script, map, character, packet)?
        else {
            return Ok(None);
        };
        let mut asset = MessageAsset::packet_only(packet_bytes);
        asset.resource_bytes = Some(resource_for_packet(packet, &asset.packet));
        Ok(Some(asset))
    }
}

fn session_with(payload: Vec<u8>, assets: TestAssets) -> io::Result<PlaybackSession> {
    common::session_with(
        payload,
        assets,
        lycoris_core::GameBuild::Usa,
        PlaybackPolicy::default(),
    )
}

fn latest(session: &mut PlaybackSession, tick: u64) -> io::Result<TickSnapshot> {
    session
        .history()
        .peek(Tick(tick))
        .cloned()
        .ok_or_else(|| io::Error::other(format!("nothing published at tick {tick}")))
}

// ---------------------------------------------------------------------------
// Host machinery: per-family execution
// ---------------------------------------------------------------------------

/// One representative command per integrated subsystem, executed in one Run,
/// and the per-family counters that say so.
///
/// `WorldStats`' three arrays are indexed by [`family_index`], so a report can
/// state executed-versus-diagnosed per family without a second pass over the
/// diagnostics. Actor (`0x22`), camera (`0x52`), message (`0x89`), the
/// head-look arm of `0x2d`, the movement pair `0x28`/`0x2a` and the chara-put
/// life flag `0xE0` all land here.
#[test]
fn every_integrated_family_executes_its_representative_command() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create(1061, 0));

    words.extend(command(0x22, 0x01 | 0x80, &[selector(1061, 0)]));

    words.extend(command(
        0x52,
        0x01 | 0x04,
        &[
            10.0f32.to_bits(),
            20.0f32.to_bits(),
            30.0f32.to_bits(),
            40.0f32.to_bits(),
            50.0f32.to_bits(),
            60.0f32.to_bits(),
        ],
    ));

    words.extend(command(0x89, 0x01 | 0x04, &[selector(280, 0), 3]));

    words.extend(command(
        0x2d,
        0x01,
        &[
            selector(1061, 0),
            (60u32 << 16) | 0x0200,
            1.0f32.to_bits(),
            2.0f32.to_bits(),
            3.0f32.to_bits(),
        ],
    ));

    words.extend(command(
        0x28,
        0x01,
        &[selector(1061, 0), 0x0000_03e8, 0x0000_0000, 0x0000_03e8],
    ));
    words.extend(command(0x2a, 0x01, &[selector(1061, 0), 0]));
    // Chara-put: the life-flag attach.
    words.extend(command(0xe0, 0x01, &[selector(1061, 0), 42]));
    words.extend(command(0x00, 0, &[]));

    let assets = TestAssets {
        packet: Some(dialogue_packet()),
        ..TestAssets::default()
    };
    let mut session = session_with(evd(&words), assets)?;
    session.advance(8)?;
    let stats = session.stats();
    for family in [
        CommandFamily::Actor,
        CommandFamily::Camera,
        CommandFamily::Message,
        CommandFamily::CharaPut,
    ] {
        let index = family_index(family);
        assert!(
            stats.family_executed[index] > 0,
            "{} executed nothing: seen {}, diagnosed {}",
            family.as_str(),
            stats.family_seen[index],
            stats.family_diagnosed[index]
        );
    }
    // The three arrays are a partition of the scalar totals.
    assert_eq!(
        stats.family_seen.iter().sum::<u64>(),
        stats.requests_seen,
        "every request is billed to exactly one family"
    );
    assert_eq!(
        stats.family_executed.iter().sum::<u64>() + stats.family_diagnosed.iter().sum::<u64>(),
        stats.requests_executed + stats.requests_diagnosed
    );

    let world = session.world();
    let id = world
        .actors
        .find(1061, 0)
        .ok_or_else(|| io::Error::other("the actor was not created"))?;
    let actor = world
        .actors
        .get(id)
        .ok_or_else(|| io::Error::other("no actor"))?;

    assert!(actor.render.no_render, "argument bit 7 hides");
    assert!(actor.render.inhibited, "the inhibition step always runs");
    assert_eq!(actor.ground_airborne_mask, 0);
    assert_eq!(
        actor.ground_effect_warmup, 3,
        "hidden actors retain the placement warm-up"
    );
    assert!(
        actor.render.hierarchy_transform,
        "the hierarchy-transform bit is always set"
    );
    // Head-look: the option arm armed a capture and the IK bit.
    assert_eq!(
        actor.head_look.flags & (0x01 | 0x04),
        0x05,
        "the option arm sets the IK bit and arms the capture"
    );
    assert!(actor.animation.head_look_requested);
    // Movement: one allocated point and a running walk.
    assert_eq!(actor.movement.points().len(), 1);
    assert_eq!(actor.movement.state(), 1, "move start armed point move");
    // This script-only fixture has no field class 2. E0 completes its
    // source NULL-manager branch without retaining a placement life binding.
    assert!(world.chara_put.is_empty());
    // Camera: the pose the frame was built from.
    let frame = world
        .camera_system
        .frame
        .ok_or_else(|| io::Error::other("no camera frame"))?;
    assert_eq!(frame.eye, [10.0, 20.0, 30.0]);
    assert_eq!(frame.target, [40.0, 50.0, 60.0]);
    // Message: the window opened on the provider's packet.
    assert_eq!(world.talk.stats.windows_opened, 1);
    assert_eq!(world.talk.snapshot.packet, 3);
    assert_eq!(
        world.talk.snapshot.file_slot,
        AttachMode::ScriptMessages.file_slot()
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Host machinery: the publication
// ---------------------------------------------------------------------------

/// The snapshot is the only thing that crosses the boundary, so
/// every new piece of per-tick state has to be in it — the camera frame, the
/// message page and each actor's head-look, movement and floor state.
#[test]
fn the_snapshot_publishes_the_camera_frame_the_message_page_and_the_actor_state() -> io::Result<()>
{
    let mut words = vec![0, 0];
    words.extend(create(1061, 0));
    words.extend(command(
        0x52,
        0x01,
        &[7.0f32.to_bits(), 8.0f32.to_bits(), 9.0f32.to_bits()],
    ));
    words.extend(command(0x89, 0x01 | 0x04, &[selector(280, 0), 0]));
    words.extend(command(
        0x2d,
        0x01,
        &[
            selector(1061, 0),
            (30u32 << 16) | 0x0200,
            0.0f32.to_bits(),
            0.0f32.to_bits(),
            0.0f32.to_bits(),
        ],
    ));
    // Keep the mode-1 script alive while observing its talk window.
    // Command 0x00 releases slot 2 and closes that window natively.
    words.extend(command(0x03, 0, &[1, 60.0_f32.to_bits()]));
    words.extend(command(0x00, 0, &[]));
    let assets = TestAssets {
        packet: Some(dialogue_packet()),
        ..TestAssets::default()
    };
    let mut session = session_with(evd(&words), assets)?;
    session.advance(6)?;
    let snapshot = latest(&mut session, 6)?;

    let frame = snapshot
        .camera_frame
        .ok_or_else(|| io::Error::other("the snapshot published no camera frame"))?;
    assert_eq!(frame.eye, [7.0, 8.0, 9.0]);

    assert!(frame.ratio_27c > 0.0);
    assert!(frame.scale_x.is_finite() && frame.scale_y.is_finite());

    assert!(
        snapshot.message.window_open(),
        "the dialogue window is open at tick 6"
    );
    assert_eq!(snapshot.message.total, 3, "three drawn tokens on the page");
    assert_eq!(
        snapshot.message.speaker.map(|(_, entry)| entry.character),
        Some(280)
    );

    let actor = snapshot
        .actors
        .iter()
        .find(|actor| actor.character == 1061)
        .ok_or_else(|| io::Error::other("no actor row"))?;
    assert_eq!(
        actor.head_look.flags & 0x04,
        0x04,
        "the published head-look carries the armed capture bit"
    );
    assert_eq!(
        actor.head_look.counters,
        [15.0, 15.0],
        "initialization starts both ease counters at 15.0 and no target has moved"
    );
    assert_eq!(actor.move_state, 0);
    assert_eq!(actor.move_index, -1);

    // Everything above enters the digest, so two states that differ in any of
    // it produce different digests.
    let mut other = snapshot.clone();
    other.camera_frame = None;
    assert_ne!(snapshot.digest(), other.digest());
    let mut third = snapshot.clone();
    third.message.signal = 7;
    assert_ne!(snapshot.digest(), third.digest());
    let mut fourth = snapshot.clone();
    if let Some(row) = fourth.actors.first_mut() {
        row.head_look.current[1] = 0.5;
    }
    assert_ne!(snapshot.digest(), fourth.digest());
    Ok(())
}

// ---------------------------------------------------------------------------
// Host machinery: the checkpoint round trip
// ---------------------------------------------------------------------------

/// A checkpoint stores actor, dynamics and particle state, the camera,
/// messages and logical audio positions. The camera system
/// and the talk runtime are world state and the head-look and movement state
/// ride on the actor store, so a capture-mutate-restore cycle has to bring all
/// four back.
#[test]
fn a_checkpoint_round_trip_restores_the_camera_message_head_look_and_movement_state()
-> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create(1061, 0));
    words.extend(command(
        0x52,
        0x01,
        &[1.0f32.to_bits(), 2.0f32.to_bits(), 3.0f32.to_bits()],
    ));
    words.extend(command(0x89, 0x01 | 0x04, &[selector(280, 0), 1]));
    words.extend(command(
        0x28,
        0x01,
        &[selector(1061, 0), 0x0000_03e8, 0x0000_0000, 0x0000_03e8],
    ));
    words.extend(command(0x2a, 0x01, &[selector(1061, 0), 0]));
    // Keep the mode-1 script alive while observing its talk window.
    // Command 0x00 releases slot 2 and closes that window natively.
    words.extend(command(0x03, 0, &[1, 60.0_f32.to_bits()]));
    words.extend(command(0x00, 0, &[]));
    let assets = TestAssets {
        packet: Some(dialogue_packet()),
        look: Some(LookFacts {
            default_rotation_speed: None,
            movement_angle_limit: None,
            interaction_bounds: None,
            attributes: LookAttributes {
                joints: 3,
                weights: [0.6, 0.1, 0.3, 0.0, 0.0, 0.0, 0.0],
                axis_z: false,
                limits: LookLimits {
                    pitch_min: -0.5,
                    pitch_max: 0.25,
                    yaw: 1.0,
                },
            },
            eye_enabled: false,
            landscape_follow: true,
            collision_attribute: 0x1cf,
            bustup: None,
        }),
        ..TestAssets::default()
    };
    let mut session = session_with(evd(&words), assets)?;
    session.advance(7)?;

    let world = session.world();
    let checkpoint = SessionCheckpoint::capture(
        session.generation(),
        session.interpreter(),
        world,
        session.last_digest(),
    );
    assert_eq!(
        checkpoint.world.camera_system.frame.map(|f| f.eye),
        Some([1.0, 2.0, 3.0])
    );
    assert!(checkpoint.world.talk.snapshot.window_open());
    let restored_move = checkpoint
        .world
        .actors
        .find(1061, 0)
        .and_then(|id| checkpoint.world.actors.get(id))
        .map(|actor| {
            (
                actor.movement.state(),
                actor.floor.attribute,
                actor.look_attributes,
            )
        });
    assert_eq!(
        restored_move.map(|row| row.0),
        Some(1),
        "the walk state is in the checkpoint"
    );
    assert_eq!(restored_move.map(|row| row.1), Some(0x1cf));
    assert!(restored_move.and_then(|row| row.2).is_some());

    // Mutate a fresh world, restore, and the four subsystems come back.
    let mut other = World::new(GameBuild::Usa, PlaybackPolicy::default());
    other.actors = ActorStore::new();
    let mut interpreter = lycoris_engine::interpreter::Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(9),
    );
    checkpoint.restore(&mut interpreter, &mut other)?;
    assert_eq!(
        other.camera_system.frame.map(|f| f.eye),
        Some([1.0, 2.0, 3.0])
    );
    assert!(other.talk.snapshot.window_open());
    assert_eq!(other.talk.snapshot.packet, 1);
    let id = other
        .actors
        .find(1061, 0)
        .ok_or_else(|| io::Error::other("the restored world has no actor"))?;
    let actor = other
        .actors
        .get(id)
        .ok_or_else(|| io::Error::other("no actor"))?;
    assert_eq!(actor.movement.state(), 1);
    assert_eq!(actor.floor.attribute, 0x1cf);
    assert!(actor.look_attributes.is_some());
    Ok(())
}

// ---------------------------------------------------------------------------
// The phase order
// ---------------------------------------------------------------------------

#[test]
fn camera_capture_follows_the_position_before_the_current_movement_step() -> io::Result<()> {
    let actor = selector(1061, 0);
    let mut words = vec![0, 0];
    words.extend(create(1061, 0));
    words.extend(command(0x55, 1, &[2, (-1.0_f32).to_bits(), actor, 0, 0, 0]));
    words.extend(command(0x28, 9, &[actor, 0, 1000, 1000]));
    words.extend(command(0x2a, 1, &[actor, 0]));
    words.extend(command(0x03, 0, &[1, 10.0_f32.to_bits()]));
    let mut session = session_with(evd(&words), TestAssets::default())?;
    session.advance(3)?;
    for _ in 0..3 {
        let world = session.world();
        let id = world.actors.find(1061, 0).unwrap();
        let before = world.actors.get(id).unwrap().placement.position.z;
        let frames = world.camera_system.stats.frames;
        session.run()?;
        let world = session.world();
        assert_eq!(world.camera_system.stats.frames, frames + 1);
        assert_eq!(world.camera_system.system.capture().position_10[2], before);
        assert!(world.actors.get(id).unwrap().placement.position.z > before);
    }
    Ok(())
}

#[test]
fn camera_samples_animation_before_background_and_actor_movement() -> io::Result<()> {
    let index_of = |phase: RunPhase| RUN_ORDER.iter().position(|entry| *entry == phase);
    let script = index_of(RunPhase::Script);
    let actors = index_of(RunPhase::Actors);
    let camera = index_of(RunPhase::Camera);
    let message = index_of(RunPhase::Message);
    let publication = index_of(RunPhase::Publication);
    let animation = index_of(RunPhase::ActorAnimation);
    let background = index_of(RunPhase::Background);
    assert!(script < animation && animation < camera);
    assert!(camera < background && background < actors);
    assert!(actors < message, "the message runs after the characters");
    assert!(camera < message);
    assert!(
        message < publication,
        "publication copies what every phase made"
    );

    let mut words = vec![0, 0];
    words.extend(command(0x89, 0x01 | 0x04, &[selector(280, 0), 0]));
    // Keep the mode-1 script alive while observing its talk window.
    // Command 0x00 releases slot 2 and closes that window natively.
    words.extend(command(0x03, 0, &[1, 60.0_f32.to_bits()]));
    words.extend(command(0x00, 0, &[]));
    let assets = TestAssets {
        packet: Some(dialogue_packet()),
        ..TestAssets::default()
    };
    let mut session = session_with(evd(&words), assets)?;
    session.run()?;
    let first = latest(&mut session, 1)?;
    assert!(first.message.window_open(), "the window opens on frame F");
    assert_eq!(first.message.revealed, 0, "and reveals nothing on it");
    session.run()?;
    let second = latest(&mut session, 2)?;
    assert!(
        second.message.revealed > 0,
        "typing starts on F+1, not on F"
    );
    Ok(())
}
