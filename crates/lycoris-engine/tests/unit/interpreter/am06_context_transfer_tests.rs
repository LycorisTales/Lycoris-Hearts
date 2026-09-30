use super::*;
use crate::{
    actors::CreateOutcome,
    animation_context::AnimDatContext,
    checkpoint::WorldState,
    world::{EventAssets, PlaybackPolicy, World, WorldHost},
};

struct Assets;
impl EventAssets for Assets {}

fn direct_script(copies: u32) -> Arc<[u8]> {
    let words = [
        0x0144_5645u32,
        0,
        0,
        // Command23, three operands, no implicit continuation.
        0x0001_0323,
        1141,
        copies << 16,
        0x0400_0001,
        0,
    ];
    Arc::from(
        words
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>(),
    )
}

#[test]
fn direct_command_copies_calling_slot_and_digest_survives_restore() -> io::Result<()> {
    for (flags, status) in [
        (0u32, 0x80u8),
        (2, 0x80),
        (4, 0x80),
        (8, 0x80),
        (14, 0x80),
        (2, 0),
    ] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let CreateOutcome::Created(id) = world.actors.create(1141, 0, None, 0)? else {
            return Err(io::Error::other("actor not created"));
        };
        world.actors.get_mut(id).unwrap().anim.set_data_attached();
        let mut interpreter =
            Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
        let mut slots = interpreter.slots_snapshot();
        let slot = &mut slots[0];
        slot.defaults.status = status;
        slot.defaults.character = 1141;
        slot.defaults.object_name = *b"ABCDEFGHIJKLMNOP";
        slot.values.local = std::array::from_fn(|i| 0x7fc0_0000 + i as u32);
        slot.float_slot = [1, 2, 3, 4];
        slot.angle_slot = [5, 6, 7, 8];
        let caller = slot.clone();
        slot.script_number = 77;
        slot.payload = Some(direct_script(flags));
        slot.cursor = Cursor(Some(12));
        interpreter.restore_slots(slots)?;
        let mut host = WorldHost {
            world: &mut world,
            assets: &mut Assets,
        };
        let report = interpreter.run(&mut host)?;
        let expected = AnimDatContext::from_slot(
            &caller,
            crate::commands::actor_semantics::AnimDatCopies {
                object_name: flags & 2 != 0 && status & 0x80 != 0,
                event_floats: flags & 4 != 0,
                slot_quads: flags & 8 != 0,
            },
        );
        assert_eq!(
            world
                .actors
                .get(id)
                .unwrap()
                .anim
                .next_parked()
                .unwrap_or_else(|| panic!(
                    "no parked request for flags {flags:#x}; commands={}, diagnostics={:?}",
                    report.commands,
                    world.diagnostics()
                ))
                .context,
            expected,
            "flags {flags:#x}"
        );
        let saved_digest = world.seeded_digest("same-pose".into());
        let saved = WorldState::capture(&world);
        world.actors.get_mut(id).unwrap().anim.refuse_parked();
        if expected != AnimDatContext::default() {
            assert_ne!(world.seeded_digest("same-pose".into()), saved_digest);
        }
        saved.restore(&mut world)?;
        assert_eq!(
            world
                .actors
                .get(id)
                .unwrap()
                .anim
                .next_parked()
                .unwrap()
                .context,
            expected
        );
        assert_eq!(world.seeded_digest("same-pose".into()), saved_digest);
    }
    Ok(())
}
