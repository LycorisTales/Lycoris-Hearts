//! Original playtest descriptor identities with controlled retained state.
//! The log does not preserve their positive Command81 predecessors. These tests
//! qualify the native numeric detach matcher, not a fabricated source attachment.
use crate::{
    accuracy::AccuracyPolicy,
    actors::{ActorId, CreateOutcome},
    background::{BackgroundSlot, BackgroundSlots},
    checkpoint::WorldState,
    commands::{
        DecodedCommand,
        request::{EngineRequest, RequestOrigin, VibrationCommand},
    },
    flags::EventFlags,
    interpreter::{Interpreter, ScriptHost},
    rng::EngineRandom,
    vibration::{MotorPair, VibDescriptor, VibState, VibrationRuntime},
    world::{
        EventAssets, MapResource, NoAssets, PlaybackPolicy, World, WorldHost,
        vibration::PreparedVibMember,
    },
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
            .any(|row| row.code == "accuracy.preview.fallback")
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

        // Pausing zeros the motors but keeps type8 pending. Matching native
        // detach still stops that retained player, independently of output.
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

struct BackgroundVibrationAssets {
    member: Option<PreparedVibMember>,
    queried_maps: Vec<u32>,
}
impl EventAssets for BackgroundVibrationAssets {
    fn prepared_map_vibration(&mut self, map: u32) -> io::Result<Option<PreparedVibMember>> {
        self.queried_maps.push(map);
        Ok(self.member.clone())
    }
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
        // Constructed action KODS: only member3 exists. The loader still owns
        // source preparation, incarnation and ordinary selected-action binding.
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
                .any(|row| row.code == "accuracy.preview.fallback")
        );
    }
    Ok(())
}

fn background_world(
    accuracy: AccuracyPolicy,
    displayed: u32,
    primary_map: u32,
    status: u16,
    resource: bool,
) -> World {
    let mut world = World::new(
        GameBuild::Usa,
        PlaybackPolicy {
            accuracy,
            ..Default::default()
        },
    );
    world.map.displayed = Some(displayed);
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
        map: if index == 0 { primary_map as u16 } else { 0 },
        status: if index == 0 { status } else { 0 },
        flags: 0,
        resource: (index == 0 && resource).then_some(MapResource {
            map: primary_map,
            serial: 17,
            disk: None,
        }),
    }));
    world.vibration.player.descriptor = VibDescriptor {
        kind: 3,
        identity: 202,
        variant: 0,
    };
    world.vibration.set_option(true);
    world.vibration.direct_play(40, 201, 1);
    world.vibration.run(1.0).unwrap();
    world.set_tick(7);
    world
}

fn request_background_vibration(world: &mut World, assets: &mut dyn EventAssets) -> io::Result<()> {
    WorldHost { world, assets }.request(EngineRequest::Vibration(VibrationCommand {
        origin: RequestOrigin {
            tick: 7,
            slot: 0,
            mode: 3,
            script: 202,
        },
        command: DecodedCommand {
            offset: 12,
            header: 0x0001_0181,
            opcode: 0x81,
            argument: 1,
            operand_count: 1,
            keep_going: false,
            operands: vec![1],
        },
    }))
}

fn assert_refusal(result: io::Result<()>, world: &World, accuracy: AccuracyPolicy, reason: &str) {
    if accuracy == AccuracyPolicy::Strict {
        let error = result.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
        assert!(error.to_string().contains(reason), "{error}");
    } else {
        result.unwrap();
        assert!(
            world
                .diagnostics()
                .iter()
                .any(|row| row.code == "accuracy.preview.fallback" && row.message.contains(reason))
        );
    }
}

#[test]
fn positive_background_vibration_ready_refuses_missing_cleanup_without_replacing_player() {
    for accuracy in [AccuracyPolicy::Strict, AccuracyPolicy::Preview] {
        let mut world = background_world(accuracy, 754, 754, 0x40, true);
        let prior = world.vibration.clone();
        let mut assets = BackgroundVibrationAssets {
            member: Some(synthetic_ready()),
            queried_maps: vec![],
        };
        let result = request_background_vibration(&mut world, &mut assets);
        assert_refusal(
            result,
            &world,
            accuracy,
            "script-aware primary detach cleanup",
        );
        assert_eq!(assets.queried_maps, [754]);
        assert_eq!(world.vibration, prior);
    }
}

#[test]
fn detached_unattached_and_null_backgrounds_do_not_consult_a_warm_vibration_source()
-> io::Result<()> {
    for (status, resource) in [(0x2000, true), (4, true), (0x40, false)] {
        let mut world = background_world(AccuracyPolicy::Strict, 754, 754, status, resource);
        let prior = world.vibration.clone();
        let mut assets = BackgroundVibrationAssets {
            member: Some(synthetic_ready()),
            queried_maps: vec![],
        };
        request_background_vibration(&mut world, &mut assets)?;
        assert!(assets.queried_maps.is_empty());
        assert_eq!(world.vibration, prior);
        assert!(world.diagnostics().is_empty());
    }
    Ok(())
}

#[test]
fn old_displayed_map_cannot_select_a_replacement_primary_vibration_source() {
    for accuracy in [AccuracyPolicy::Strict, AccuracyPolicy::Preview] {
        let mut world = background_world(accuracy, 163, 754, 0x40, true);
        let prior = world.vibration.clone();
        let mut assets = BackgroundVibrationAssets {
            member: Some(synthetic_ready()),
            queried_maps: vec![],
        };
        let result = request_background_vibration(&mut world, &mut assets);
        assert_refusal(
            result,
            &world,
            accuracy,
            "does not match the attached primary resource",
        );
        assert!(assets.queried_maps.is_empty());
        assert_eq!(world.vibration, prior);
    }
}

#[test]
fn qualified_absent_background_vibration_is_a_noop_that_preserves_the_player() -> io::Result<()> {
    let mut world = background_world(AccuracyPolicy::Strict, 754, 754, 0x40, true);
    let prior = world.vibration.clone();
    let mut assets = BackgroundVibrationAssets {
        member: Some(PreparedVibMember::Absent),
        queried_maps: vec![],
    };
    request_background_vibration(&mut world, &mut assets)?;
    assert_eq!(assets.queried_maps, [754]);
    assert_eq!(world.vibration, prior);
    assert!(world.diagnostics().is_empty());
    Ok(())
}
