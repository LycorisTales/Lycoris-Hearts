use super::*;
use crate::{
    actors::{AttributeFacts, CloneOutcome, CreateOutcome},
    commands::{DecodedCommand, request::RequestOrigin},
    world::{NoAssets, PlaybackPolicy},
};
use lycoris_core::GameBuild;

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

#[test]
fn every_flag_form_writes_the_rcad_and_the_selected_walk_record() {
    let (mut world, _, weapon) = fixture();
    let actor = world.actors.get_mut(weapon).unwrap();
    actor.collision_present = true;
    actor.camera_walk = Some(crate::character_display::CharacterWalk {
        height: 50.0,
        radius: 20.0,
        half_x: 1.0,
        half_z: 2.0,
        kind: 1,
        centre_x: 3.0,
        centre_z: 4.0,
    });
    // 0x20 = +0C rotation speed, (flags >> 10) & 3 == 2 sets +0B bit6, and
    // 0x1000 writes walk record +10/+14 from word one and +0C from word two.
    let operands = vec![2070, 0x1820, 0.25f32.to_bits(), (500 << 16) | 250, 1200];
    let command = DecodedCommand {
        offset: 12,
        header: 0x8000_0031 | (1 << 16) | ((operands.len() as u32) << 8),
        opcode: 0x31,
        argument: 1,
        operand_count: operands.len() as u8,
        keep_going: true,
        operands,
    };
    let mutation = world.decode_actor_mutation(&command, None).unwrap();
    world
        .apply_mutation(&mut NoAssets, origin(), 0x31, mutation, None)
        .unwrap();
    let actor = world.actors.get(weapon).unwrap();
    assert_eq!(actor.default_rotation_speed, Some(0.25));
    assert_eq!(actor.attributes.unwrap().ground_sound_flags & 0x40, 0x40);
    let walk = actor.camera_walk.unwrap();
    assert_eq!((walk.half_x, walk.half_z, walk.radius), (2.5, 5.0, 12.0));
}
