use super::*;
use crate::{flags::EventFlags, rng::EngineRandom, world::PlaybackPolicy};
use lycoris_core::GameBuild;
use std::sync::Arc;
fn slot() -> ScriptSlot {
    // frame 0: A0/4; yield; frame 10: A0/4; yield; end.
    let mut words = vec![
        0x01445645u32,
        0,
        10,
        0xb00000f0,
        0x800400a0,
        0x100000f0,
        0xb0000af0,
        0x800400a0,
        0x100000f0,
        0x700000f0,
        5,
        3,
        5,
        6,
        8,
        9,
    ];
    let mut slot = ScriptSlot::empty(48);
    slot.payload = Some(Arc::from(
        words
            .drain(..)
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>(),
    ));
    slot.defaults.status = 14;
    slot.defaults.character = 222;
    slot
}
#[test]
fn seek_uses_paired_resume_markers_and_signed_frames() -> io::Result<()> {
    let mut slot = slot();
    assert_eq!(seek(&mut slot, -2.0)?, (0, false));
    assert_eq!(slot.cursor, Cursor(Some(12)));
    assert_eq!(seek(&mut slot, 0.0)?, (0, true));
    assert_eq!(seek(&mut slot, 5.0)?, (10, true));
    assert_eq!(slot.cursor, Cursor(Some(20)));
    assert_eq!(seek(&mut slot, 10.0)?, (10, true));
    assert_eq!(slot.cursor, Cursor(Some(24)));
    assert_eq!(frame(0x3ffffef0), Some(-2));
    Ok(())
}

#[test]
fn rejected_main_admission_does_not_fetch_or_mutate_private_script() -> io::Result<()> {
    struct Probe(usize);
    impl EventAssets for Probe {
        fn animation_script(
            &mut self,
            _: crate::animation_driver::ClipAddress,
        ) -> io::Result<Option<Arc<[u8]>>> {
            self.0 += 1;
            Ok(None)
        }
    }
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let crate::actors::CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
        panic!("actor");
    };
    world.actors.get_mut(id).unwrap().animation.clip = Some(crate::animation_driver::ClipAddress {
        disk: lycoris_core::DiskIndex(1),
        set: 1,
        index: 1,
        slot: 0,
    });
    world.actors.get_mut(id).unwrap().animation.switches = 1;
    let mut interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    let mut assets = Probe(0);
    for gate in 0..5 {
        let actor = world.actors.get_mut(id).unwrap();
        actor.data_attached = gate != 0;
        actor.render.no_render = gate == 1;
        actor.halt_mask = u8::from(gate == 2);
        actor.animation.clone_source = (gate == 3).then_some(id);
        let before = actor.animation.script.clone();
        run(
            &mut world,
            &mut assets,
            &mut interpreter,
            id,
            if gate == 4 { 0.0 } else { 1.0 },
        )?;
        assert_eq!(world.actors.get(id).unwrap().animation.script, before);
        assert_eq!(assets.0, 0);
    }
    // A character that passes every other gate still needs animation's own handler.
    run(&mut world, &mut assets, &mut interpreter, id, 1.0)?;
    assert_eq!(assets.0, 0);
    world.actors.get_mut(id).unwrap().anim.set_data_attached();
    // Character ownership may outlive animation detach; native checks +08.
    world.actors.get_mut(id).unwrap().clone_of = Some(id);
    run(&mut world, &mut assets, &mut interpreter, id, 1.0)?;
    assert_eq!(
        assets.0, 1,
        "admitted actor reaches the private script owner"
    );
    Ok(())
}
