use super::*;
use crate::{
    actors::{AttributeFacts, CloneOutcome, CreateOutcome},
    commands::{DecodedCommand, actor_semantics::Effect, request::RequestOrigin},
    flags::EventFlags,
    interpreter::Interpreter,
    pad::{CIRCLE, Ps2PadState},
    rng::EngineRandom,
    world::{EventAssets, NoAssets, PlaybackPolicy},
};
use lycoris_core::GameBuild;
use std::sync::Arc;

fn fixture() -> (World, ActorId, ActorId) {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(hero) = world.actors.create(1, 0, None, 0).unwrap() else {
        panic!("hero allocation failed");
    };
    let CreateOutcome::Created(weapon) = world.actors.create(2070, 0, None, 0).unwrap() else {
        panic!("weapon allocation failed");
    };
    world.slot_defaults = (2070, 0);
    let actor = world.actors.get_mut(weapon).unwrap();
    actor.data_attached = true;
    actor.attributes = Some(AttributeFacts::default());
    actor.action = Some(1);
    actor.interaction_bounds = Some(InteractionBounds {
        radius: 300.0,
        min_y: -120.0,
        max_y: 120.0,
        offset_x: 0.0,
        offset_z: 0.0,
    });
    (world, hero, weapon)
}

fn source_command(character: Option<u32>, values: [u32; 3]) -> DecodedCommand {
    let mut operands = character.into_iter().collect::<Vec<_>>();
    operands.extend([0x200, values[0], values[1], values[2]]);
    let argument = u8::from(character.is_some());
    DecodedCommand {
        offset: 12,
        header: 0x8000_0031 | (u32::from(argument) << 16) | ((operands.len() as u32) << 8),
        opcode: 0x31,
        argument,
        operand_count: operands.len() as u8,
        keep_going: true,
        operands,
    }
}

fn origin() -> RequestOrigin {
    RequestOrigin {
        tick: 0,
        slot: 0,
        mode: 2,
        script: 1,
    }
}

fn lanes(world: &World, actor: ActorId) -> [f32; 5] {
    let value = world.actors.get(actor).unwrap().interaction_bounds.unwrap();
    [
        value.radius,
        value.min_y,
        value.max_y,
        value.offset_x,
        value.offset_z,
    ]
}

#[test]
fn authored_weapon_bounds_run_in_both_ordered_adapters_and_repeat_without_gap() {
    // Actual 1758#7.1/2/1 offset0C/header80000431, whose sibling RCAD
    // 1758#0.1/0 has156 bytes and initial radius300/minY-120/maxY120.
    for full in [false, true] {
        let (mut world, _, weapon) = fixture();
        let command = source_command(None, [0x0064_0000, 0x0078_ff88, 0]);
        let mut interpreter = Interpreter::new(
            EventFlags::from_words([0; 256]),
            EngineRandom::from_seed(123),
        );
        let random = interpreter.random.clone();
        for _ in 0..2 {
            let mutation = world.decode_actor_mutation(&command, None).unwrap();
            assert!(
                !mutation
                    .effects
                    .iter()
                    .any(|effect| matches!(effect, Effect::Unimplemented(_)))
            );
            if full {
                world
                    .apply_mutation_with_scripts(
                        &mut NoAssets,
                        origin(),
                        0x31,
                        mutation,
                        &mut interpreter,
                    )
                    .unwrap();
            } else {
                world
                    .apply_mutation(&mut NoAssets, origin(), 0x31, mutation, None)
                    .unwrap();
            }
            assert_eq!(lanes(&world, weapon), [100.0, -120.0, 120.0, 0.0, 0.0]);
        }
        assert_eq!(interpreter.random, random);
        assert!(
            !world
                .diagnostics
                .iter()
                .any(|event| event.code == "session.actor.arm_unimplemented")
        );
    }
}

#[test]
fn shared_rcad_halfwords_sign_extend_and_checkpoint_model_lifetime_stays_owned() {
    let (mut world, _, weapon) = fixture();
    let CloneOutcome::Created(clone) = world.actors.create_clone(weapon, 0, 1, 0).unwrap() else {
        panic!("native clone allocation failed");
    };
    world
        .actors
        .get_mut(clone)
        .unwrap()
        .interaction_bounds
        .as_mut()
        .unwrap()
        .radius = 999.0;
    let saved = world.actors.clone();
    let digest = world.seeded_digest("attribute checkpoint".into());
    // Raw low half of word0 is unused. All five written halfwords are signed
    // when read by the existing consumer, including both i16 boundaries.
    let command = source_command(
        Some((1 << 16) | 2070),
        [0x8000_ffff, 0x7fff_fffe, 0x001e_ffec],
    );
    let mutation = world.decode_actor_mutation(&command, None).unwrap();
    world
        .apply_mutation(&mut NoAssets, origin(), 0x31, mutation, None)
        .unwrap();
    assert_eq!(
        lanes(&world, weapon),
        [-32768.0, -2.0, 32767.0, -20.0, 30.0]
    );
    assert_eq!(lanes(&world, clone), lanes(&world, weapon));
    assert_ne!(world.seeded_digest("attribute checkpoint".into()), digest);
    world.actors = saved;
    assert_eq!(world.seeded_digest("attribute checkpoint".into()), digest);
    world
        .actors
        .get_mut(weapon)
        .unwrap()
        .invalidate_model_facts();
    assert!(
        world
            .actors
            .get(weapon)
            .unwrap()
            .interaction_bounds
            .is_none()
    );
    let stale = lanes(&world, clone);
    let mutation = world.decode_actor_mutation(&command, None).unwrap();
    world
        .apply_mutation(&mut NoAssets, origin(), 0x31, mutation, None)
        .unwrap();
    assert_eq!(
        lanes(&world, clone),
        stale,
        "NULL source cannot use a stale clone RCAD view"
    );
    assert!(
        world
            .diagnostics
            .iter()
            .any(|event| event.code == "session.actor.engine_error")
    );
}

#[derive(Default)]
struct InteractionAssets {
    queried: usize,
}
impl EventAssets for InteractionAssets {
    fn person_act_script_for_action(
        &mut self,
        character: u16,
        variant: u16,
        action: u16,
        member: u8,
        script: Option<u32>,
    ) -> io::Result<Option<Arc<[u8]>>> {
        assert_eq!(
            (character, variant, action, member, script),
            (2070, 0, 1, 4, None)
        );
        self.queried += 1;
        Ok(Some(Arc::from(&b"EVD\x01"[..])))
    }
}

#[test]
fn native_bounds_write_changes_the_existing_interaction_range_consumer() {
    let (mut world, hero, weapon) = fixture();
    world.actors.get_mut(weapon).unwrap().placement.position.z = 150.0;
    let circle = Ps2PadState {
        connected: true,
        pressed: CIRCLE,
        ..Default::default()
    };
    let mut assets = InteractionAssets::default();
    assert!(
        world
            .run_actor_interaction(&mut assets, hero, circle, None)
            .unwrap()
    );
    assert_eq!(assets.queried, 1);
    world.pending_script_starts.clear();
    let command = source_command(None, [0x0064_0000, 0x0078_ff88, 0]);
    let mutation = world.decode_actor_mutation(&command, None).unwrap();
    world
        .apply_mutation(&mut NoAssets, origin(), 0x31, mutation, None)
        .unwrap();
    assert!(
        !world
            .run_actor_interaction(&mut assets, hero, circle, None)
            .unwrap()
    );
    assert_eq!(assets.queried, 1, "range refusal precedes script lookup");
    assert!(world.pending_script_starts.is_empty());
}
