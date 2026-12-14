//! Vibration descriptor identities from a play log, with controlled stored
//! state. The log does not keep the command 0x81 attachments before them, so
//! these tests check the numeric detach matcher, not a made-up attachment.
use crate::{
    accuracy::AccuracyPolicy,
    actors::{ActorId, CreateOutcome},
    checkpoint::WorldState,
    commands::{
        DecodedCommand,
        request::{EngineRequest, RequestOrigin, VibrationCommand},
    },
    flags::EventFlags,
    interpreter::{Interpreter, ScriptHost},
    rng::EngineRandom,
    vibration::{MotorPair, VibDescriptor, VibState, VibrationRuntime},
    world::{NoAssets, PlaybackPolicy, World, WorldHost, vibration::PreparedVibMember},
};
use lycoris_core::GameBuild;
use std::{io, sync::Arc};

const ORIGINAL_DETACH_PAIRS: [(u16, u16); 9] = [
    (1063, 100),
    (1064, 100),
    (2062, 100),
    (2126, 100),
    (265, 0),
    (4013, 0),
    (4013, 1),
    (4013, 9),
    (96, 0),
];

fn create(world: &mut World, character: u16, variant: u16, tick: u64) -> io::Result<ActorId> {
    match world
        .actors
        .create(u32::from(character), u32::from(variant), None, tick)?
    {
        CreateOutcome::Created(id) => Ok(id),
        other => Err(io::Error::other(format!(
            "controlled detach actor: {other:?}"
        ))),
    }
}

fn empty_scripts() -> Interpreter {
    Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1))
}

fn digest(world: &World) -> String {
    world.seeded_digest("playtest-vibration-descriptor-lifetime-v1".into())
}

#[derive(Debug, PartialEq)]
struct LifetimeBoundary {
    tick: u64,
    owner: Option<ActorId>,
    actor_count: usize,
    vibration: VibrationRuntime,
    digest: String,
}

fn boundary(world: &World, character: u16, variant: u16, tick: u64) -> LifetimeBoundary {
    LifetimeBoundary {
        tick,
        owner: world.actors.find(u32::from(character), u32::from(variant)),
        actor_count: world.actors.iter().count(),
        vibration: world.vibration.clone(),
        digest: digest(world),
    }
}

fn lifetime_tail(
    world: &mut World,
    character: u16,
    variant: u16,
    original: ActorId,
    other_variant: ActorId,
) -> io::Result<Vec<LifetimeBoundary>> {
    let descriptor = VibDescriptor {
        kind: 1,
        identity: character,
        variant,
    };
    let mut scripts = empty_scripts();
    let mut rows = Vec::new();
    let before = world.vibration.clone();
    world.set_tick(2);
    world.stop_character_for_detach_with_scripts(
        &mut NoAssets,
        Some(&mut scripts),
        other_variant,
    )?;
    assert_eq!(
        world.vibration, before,
        "variant mismatch for {character}/{variant}"
    );
    rows.push(boundary(world, character, variant, 2));

    world.set_tick(3);
    assert!(world.remove_actor_with_scripts(&mut NoAssets, Some(&mut scripts), original)?);
    assert_eq!(world.vibration.player.state, VibState::Stopped);
    assert_eq!(world.vibration.requested_pair(), MotorPair::default());
    assert_eq!(world.vibration.player.descriptor, descriptor);
    assert!(world.actors.get(original).is_none());
    rows.push(boundary(world, character, variant, 3));

    world.set_tick(4);
    let replacement = create(world, character, variant, 4)?;
    assert_ne!(replacement, original, "actor lifetime must change");
    world.vibration.direct_play(10, 80, 1);
    world.run_vibration(1.0, 4)?;
    assert_eq!(world.vibration.player.descriptor, descriptor);
    assert_eq!(
        world.vibration.requested_pair(),
        MotorPair {
            small: true,
            large: 80
        }
    );
    rows.push(boundary(world, character, variant, 4));

    world.set_tick(5);
    let before_stale_detach = world.vibration.clone();
    assert!(!world.remove_actor_with_scripts(&mut NoAssets, Some(&mut scripts), original)?);
    assert_eq!(world.vibration, before_stale_detach);
    rows.push(boundary(world, character, variant, 5));

    world.set_tick(6);
    assert!(world.remove_actor_with_scripts(&mut NoAssets, Some(&mut scripts), replacement)?);
    assert_eq!(world.vibration.player.state, VibState::Stopped);
    assert_eq!(world.vibration.requested_pair(), MotorPair::default());
    assert_eq!(world.vibration.player.descriptor, descriptor);
    rows.push(boundary(world, character, variant, 6));
    assert!(
        !world
            .diagnostics()
            .iter()
            .any(|row| row.code == "runtime.fallback")
    );
    Ok(rows)
}

#[test]
fn original_character_vibration_descriptor_pairs_keep_numeric_lifetime_after_restore()
-> io::Result<()> {
    for (character, variant) in ORIGINAL_DETACH_PAIRS {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let owner = create(&mut world, character, variant, 0)?;
        let other = create(&mut world, character, variant + 1, 0)?;
        // This controlled latch is explicit: no earlier positive81 source is
        // reconstructed from a command count or from the historical map hint.
        world.vibration.player.descriptor = VibDescriptor {
            kind: 1,
            identity: character,
            variant,
        };
        world.vibration.set_option(true);
        world.vibration.direct_play(10, 200, 0);
        world.set_tick(1);
        world.run_vibration(1.0, 1)?;
        assert!(world.vibration.player.attachment.is_none());
        let saved = WorldState::capture(&world);
        let before = digest(&world);
        let expected = lifetime_tail(&mut world, character, variant, owner, other)?;
        let mut restored = World::new(GameBuild::Usa, PlaybackPolicy::default());
        saved.restore(&mut restored)?;
        restored.set_tick(1);
        assert_eq!(digest(&restored), before);
        assert_eq!(
            lifetime_tail(&mut restored, character, variant, owner, other)?,
            expected
        );

        // Pausing zeros the motors but keeps type 8 pending. A matching
        // detach still stops that pending player, independently of output.
        saved.restore(&mut restored)?;
        restored.set_tick(1);
        restored.vibration.pause(true)?;
        assert!(restored.vibration.holds_trigger8());
        let paused = WorldState::capture(&restored);
        let paused_digest = digest(&restored);
        restored.stop_character_for_detach_with_scripts(
            &mut NoAssets,
            Some(&mut empty_scripts()),
            owner,
        )?;
        let stopped = restored.vibration.clone();
        assert_eq!(stopped.player.state, VibState::Stopped);
        assert!(!stopped.holds_trigger8());
        assert_eq!(
            stopped.player.descriptor,
            VibDescriptor {
                kind: 1,
                identity: character,
                variant
            }
        );
        let stopped_digest = digest(&restored);
        let mut cold = World::new(GameBuild::Usa, PlaybackPolicy::default());
        paused.restore(&mut cold)?;
        cold.set_tick(1);
        assert_eq!(digest(&cold), paused_digest);
        cold.stop_character_for_detach_with_scripts(
            &mut NoAssets,
            Some(&mut empty_scripts()),
            owner,
        )?;
        assert_eq!(cold.vibration, stopped);
        assert_eq!(digest(&cold), stopped_digest);
    }
    Ok(())
}

fn synthetic_ready() -> PreparedVibMember {
    // A well-formed constructed VIB, not a claimed actual map member7.
    let bytes: Vec<_> = [0x0042_4956u32, 0, 0, 0, 200, 0x800a_0000, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    PreparedVibMember::prepare(Arc::from("synthetic-background-vib/7"), Some(bytes.into()))
}

#[test]
fn battle_action_vibration_uses_loaded_member_and_retires_with_character() -> io::Result<()> {
    use crate::{
        character_files::{CharacterFileKey, SourceSpan},
        vibration::VibSourceOwner,
        world::action_files::ActionBinding,
    };

    for accuracy in [AccuracyPolicy::Strict, AccuracyPolicy::Preview] {
        let mut world = World::new(
            GameBuild::Usa,
            PlaybackPolicy {
                accuracy,
                ..Default::default()
            },
        );
        assert!(!world.field_active);
        let actor = create(&mut world, 1, 0, 0)?;
        let key = CharacterFileKey::action(1, 3);
        let PreparedVibMember::Ready { bytes, .. } = synthetic_ready() else {
            unreachable!();
        };
        // Constructed action KODS: only member3 exists. The loader still does
        // the file preparation, instance creation and ordinary selected-action binding.
        let mut archive = Vec::from(&b"Kods"[..]);
        for word in [4u32, u32::MAX, u32::MAX, u32::MAX, 0] {
            archive.extend_from_slice(&word.to_le_bytes());
        }
        archive.extend_from_slice(&bytes);
        let span = SourceSpan {
            disk: 1207,
            offset: 0,
            length: archive.len() as u64,
        };
        let incarnation = world
            .character_files
            .load(key, Some(span), None)
            .incarnation()
            .unwrap();
        world
            .character_files
            .complete(key, incarnation, archive.into())?;
        world.action_bindings.insert(
            actor,
            ActionBinding {
                key,
                pending: false,
            },
        );
        world.prepare_vibration_sources()?;
        world.slot_defaults = (1, 0);
        world.vibration.set_option(true);
        WorldHost {
            world: &mut world,
            assets: &mut NoAssets,
        }
        .request(EngineRequest::Vibration(VibrationCommand {
            origin: RequestOrigin {
                tick: 0,
                slot: 0,
                mode: 2,
                script: 3,
            },
            command: DecodedCommand {
                offset: 12,
                header: 0x0000_0181,
                opcode: 0x81,
                argument: 0,
                operand_count: 1,
                keep_going: false,
                operands: vec![1],
            },
        }))?;
        assert_eq!(world.vibration.player.state, VibState::Playing);
        let attachment = world.vibration.player.attachment.as_ref().unwrap();
        assert_eq!(attachment.key.member, 3);
        assert_eq!(
            attachment.key.owner,
            VibSourceOwner::Character {
                character: 1,
                kind: key.kind,
                list: 3,
                incarnation,
            }
        );
        let saved = WorldState::capture(&world);
        world.run_vibration(1.0, 1)?;
        let played = world.vibration.clone();
        saved.restore(&mut world)?;
        world.run_vibration(1.0, 1)?;
        assert_eq!(world.vibration, played);
        world.stop_character_for_detach_with_scripts(
            &mut NoAssets,
            Some(&mut empty_scripts()),
            actor,
        )?;
        assert_eq!(world.vibration.player.state, VibState::Stopped);
        assert_eq!(world.vibration.requested_pair(), MotorPair::default());
        assert!(
            !world
                .diagnostics()
                .iter()
                .any(|row| row.code == "runtime.fallback")
        );
    }
    Ok(())
}

/// Data-index member 8 on the USA disc is the archive sentinel: command 0x80
/// faults resolving it, so the global file object never loads and command
/// 0x81 kind 4 takes the no-call path.
#[test]
fn global_vibration_source_follows_the_data_index() -> io::Result<()> {
    use crate::world::vibration::{GlobalVibLookup, global_vibration_offset};
    struct UsaIndex;
    impl crate::world::EventAssets for UsaIndex {
        fn global_vibration_lookup(&mut self, _number: u16) -> io::Result<Option<GlobalVibLookup>> {
            Ok(Some(GlobalVibLookup::Sentinel))
        }
    }
    let request = |opcode: u8, argument: u8| {
        EngineRequest::Vibration(VibrationCommand {
            origin: RequestOrigin {
                tick: 0,
                slot: 0,
                mode: 1,
                script: 3,
            },
            command: DecodedCommand {
                offset: 0,
                header: u32::from(opcode) | 0x100 | (u32::from(argument) << 16),
                opcode,
                argument,
                operand_count: 1,
                keep_going: false,
                operands: vec![1],
            },
        })
    };
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let before = world.vibration.clone();
    let mut assets = UsaIndex;
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut assets,
    };
    let fault = host.request(request(0x80, 0)).unwrap_err();
    assert_eq!(fault.kind(), io::ErrorKind::InvalidData);
    host.request(request(0x81, 3))?;
    assert_eq!(world.vibration, before);

    // A real member-8 table (the Japanese index's two-byte form).
    let table = [
        &b"Kods"[..],
        &0x401b_0004u32.to_le_bytes()[..],
        &[0u8, 0, 0, 0, 1, 0, 1, 0][..],
    ]
    .concat();
    assert_eq!(
        global_vibration_offset(&table, 0, 0)?,
        GlobalVibLookup::Miss
    );
    assert_eq!(
        global_vibration_offset(&table, 0, 1)?,
        GlobalVibLookup::Span {
            sector: 0,
            bytes: 0x800
        }
    );
    assert_eq!(
        global_vibration_offset(&table, 0, 3)?,
        GlobalVibLookup::Miss
    );
    Ok(())
}

#[test]
fn a_global_sequence_is_published_once_after_preparation() -> io::Result<()> {
    use crate::world::vibration::GlobalVibLookup;
    struct Source(u32);
    impl crate::world::EventAssets for Source {
        fn global_vibration_lookup(&mut self, _: u16) -> io::Result<Option<GlobalVibLookup>> {
            Ok(Some(GlobalVibLookup::Span {
                sector: 2,
                bytes: 28,
            }))
        }
        fn prepare_global_vibration(
            &mut self,
            sector: u32,
            bytes: u32,
        ) -> io::Result<Option<Arc<[u8]>>> {
            assert_eq!((sector, bytes), (2, 28));
            self.0 += 1;
            let PreparedVibMember::Ready { bytes, .. } = synthetic_ready() else {
                unreachable!()
            };
            Ok(Some(bytes))
        }
    }
    let mut world = World::new(GameBuild::Debug, PlaybackPolicy::default());
    let mut source = Source(0);
    let command = |opcode: u8, argument: u8| {
        EngineRequest::Vibration(VibrationCommand {
            origin: RequestOrigin {
                tick: 0,
                slot: 0,
                mode: 1,
                script: 1,
            },
            command: DecodedCommand {
                offset: 0,
                header: u32::from(opcode) | 0x100 | (u32::from(argument) << 16),
                opcode,
                argument,
                operand_count: 1,
                keep_going: false,
                operands: vec![1],
            },
        })
    };
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut source,
    };
    let wait = crate::wait::TriggerRecord {
        kind: 2,
        flags: 1,
        ..Default::default()
    };
    host.request(command(0x80, 0))?;
    assert_eq!(host.check_trigger(wait), Some(true));
    host.request(command(0x81, 3))?;
    assert!(host.world.vibration.player.attachment.is_none());
    host.world.prepare_global_vibration(host.assets)?;
    assert_eq!(host.check_trigger(wait), Some(false));
    host.request(command(0x81, 3))?;
    assert!(host.world.vibration.player.attachment.is_some());
    host.request(command(0x80, 0))?;
    host.world.prepare_global_vibration(host.assets)?;
    assert_eq!(source.0, 1);
    Ok(())
}
