//! Character parameter, scheduling, and world-state regression tests.
use super::*;
use crate::{
    actors::CreateOutcome,
    checkpoint::WorldState,
    flags::EventFlags,
    interpreter::{Interpreter, ScriptHost},
    rng::EngineRandom,
};

#[path = "playtest_vibration_tests.rs"]
mod playtest_vibration;

struct Assets;
impl EventAssets for Assets {}

#[test]
fn equipped_character_getters_follow_native_bank_order_and_read_only_gate() -> io::Result<()> {
    use crate::{
        game_state::{ITEM_PARAMETER_BYTES, SessionSeed},
        inventory::ItemInfo,
    };
    use std::sync::Arc;
    let mut world = World::new_session(GameBuild::Usa, PlaybackPolicy::default());
    for code in [22, 23] {
        assert_eq!(
            WorldHost {
                world: &mut world,
                assets: &mut Assets
            }
            .character_parameter(2, 0, code, None),
            Some(0)
        );
    }
    let mut table = vec![0u8; ITEM_PARAMETER_BYTES];
    for (item, kind) in [(1, 1), (2, 2), (3, 1), (4, 2), (5, 3)] {
        table[item * 28 + 0x14] = kind << 4;
    }
    let mut seed =
        SessionSeed::blank(GameBuild::Usa, "equipment-getters".into(), Arc::from(table))?;
    let ready = seed.ready_mut().unwrap();
    let inventory = &mut ready.state.people.get_mut(2).unwrap().inventory;
    inventory.first[0] = ItemInfo([5, 0, 1, 1]); // equipped, wrong kind
    inventory.first[1] = ItemInfo([1, 0, 1, 0]); // weapon, not equipped
    inventory.first[2] = ItemInfo([2, 0, 1, 1]); // first armor
    inventory.first[4] = ItemInfo([1, 0, 1, 1]); // after sentinel: excluded
    inventory.second[0] = ItemInfo([3, 0, 1, 1]);
    inventory.second[1] = ItemInfo([4, 0, 1, 1]);
    inventory.second[3] = ItemInfo([1, 0, 1, 1]); // excluded independently
    let original = inventory.clone();
    world.install_session_seed(ready.clone());
    for (code, expected) in [(22, 3), (23, 2)] {
        let mut host = WorldHost {
            world: &mut world,
            assets: &mut Assets,
        };
        for variant in [0, 9, u32::MAX] {
            assert_eq!(
                host.character_parameter(2, variant, code, None),
                Some(expected)
            );
            assert_eq!(
                host.character_parameter(2, variant, code, Some(99)),
                Some(0)
            );
        }
        assert_eq!(host.character_parameter(3, 0, code, None), Some(0));
        for character in [305, u32::MAX] {
            assert_eq!(host.character_parameter(character, 0, code, None), Some(0));
        }
    }
    let seed = world.session_seed.as_mut().unwrap();
    assert_eq!(seed.state.people.get(2).unwrap().inventory, original);
    seed.state.people.get_mut(2).unwrap().inventory.first[1].set_flags(1);
    assert_eq!(
        WorldHost {
            world: &mut world,
            assets: &mut Assets
        }
        .character_parameter(2, 0, 22, None),
        Some(1)
    );
    // A present invalid table is not native null-person behavior. Keep the
    // host's unsupported-read boundary instead of inventing an empty loadout.
    world
        .session_seed
        .as_mut()
        .unwrap()
        .resources
        .item_parameters = Arc::from([0u8; 27]);
    assert_eq!(
        WorldHost {
            world: &mut world,
            assets: &mut Assets
        }
        .character_parameter(2, 0, 22, None),
        None
    );
    world
        .session_seed
        .as_mut()
        .unwrap()
        .resources
        .item_parameters = Arc::from([0u8; 28]);
    assert_eq!(
        WorldHost {
            world: &mut world,
            assets: &mut Assets
        }
        .character_parameter(2, 0, 23, None),
        None
    );
    assert_eq!(world.stats.character_parameter_writes, 0);
    Ok(())
}

#[test]
fn condition_fallback_keeps_default_and_local_variants() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.field_active = true;
    world.event_leave.add(22, 3);
    for (variant, frame) in [(0, 12.), (3, 37.)] {
        let CreateOutcome::Created(id) = world.actors.create(22, variant, None, 0)? else {
            panic!()
        };
        let actor = world.actors.get_mut(id).unwrap();
        actor.anim.set_data_attached();
        actor.anim.advance(frame);
    }
    let interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    let mut slot = interpreter.slot(0).unwrap().clone();
    slot.defaults.character = 22;
    slot.defaults.variant = 3;
    slot.values.local[0] = 22 | (3 << 16);
    let slots = [slot];
    let view = crate::interpreter::ConditionSlots::new(&slots, 0);
    for (reference, packed, frame, leave) in [
        (9953, 22 | (3 << 16), 37, 0),
        (0, 22 | (3 << 16), 37, 0),
        (22, 22, 12, 1),
    ] {
        for (getter, expected) in [(26, packed), (65, leave), (69, frame)] {
            let result = WorldHost {
                world: &mut world,
                assets: &mut Assets,
            }
            .condition_base(7, reference | (getter << 16), 0, &view)
            .unwrap();
            assert_eq!(
                result.left, expected,
                "reference {reference}, getter {getter}"
            );
        }
    }
    Ok(())
}

#[test]
fn manager_admission_gates_eye_rng_and_movement_through_real_run() -> io::Result<()> {
    for (attached, hidden, halted) in [
        (true, false, 0),
        (true, false, 8),
        (true, true, 0),
        (false, false, 0),
    ] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
            panic!()
        };
        let actor = world.actors.get_mut(id).unwrap();
        actor.data_attached = attached;
        actor.render.no_render = hidden;
        actor.halt_mask = halted;
        actor.render.differential_motion = true;
        actor
            .movement
            .straight_move(crate::movement::straight_set_param(
                [1., 0., 0., 1.],
                None,
                None,
                None,
                2.,
            ));
        let eye = &mut actor.head_look.eye;
        eye.binding_initialized = true;
        eye.enabled = true;
        eye.bound = true;
        eye.model_morph_object = Some(crate::animation_colour::ColourObjectId {
            tree_offset: 0,
            node: 0,
        });
        eye.set_eye_move_type(2);
        let before = *eye;
        let mut interpreter = Interpreter::new(
            EventFlags::from_words([0; 256]),
            EngineRandom::from_seed(123),
        );
        let mut expected = interpreter.random.clone();
        let admitted = attached && !hidden && halted == 0;
        if admitted {
            for _ in 0..4 {
                expected.draw();
            }
        }
        world.run_actors_with_scripts(&mut Assets, 1., Some(&mut interpreter))?;
        assert_eq!(interpreter.random.state(), expected.state());
        let actor = world.actors.get(id).unwrap();
        assert_eq!(actor.placement.position.x, if admitted { 1. } else { 0. });
        if !admitted {
            assert_eq!(actor.head_look.eye, before);
        }
    }
    Ok(())
}

#[test]
fn movement_fast_random_survives_camera_transition_and_restore() -> io::Result<()> {
    let mut policy = PlaybackPolicy::default();
    policy.particle_fast_seed = 123;
    let mut world = World::new(GameBuild::Usa, policy);
    let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
        panic!()
    };
    let actor = world.actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor
        .movement
        .vibration_position(crate::movement::VibrationParams {
            attribute: 1,
            count: crate::movement::VibrationCount::Frames(2.),
            field_0c: 0.,
            field_10: std::f32::consts::FRAC_PI_2,
            field_14: 0.,
            field_18: 10.,
            field_1c: 0.,
            field_20: 5.,
            field_24: 1.,
        });
    let saved = WorldState::capture(&world);
    for _ in 0..2 {
        world.run_actors(&mut Assets, 1.)?;
        world.run_camera(&mut Assets, 1.)?;
        // Two USA2BE884 draws from the single 37EDE0 word seeded123.
        assert_eq!(world.particles.random().parts().0.seed(), 1_868_869_221);
        assert_eq!(world.faces.fast_random_state().seed(), 1_868_869_221);
        assert_eq!(world.camera_system.system.noise_seed(), 1_868_869_221);
        saved.restore(&mut world)?;
    }
    Ok(())
}

#[test]
fn field_transition_restores_owned_state_and_next_run() -> io::Result<()> {
    use super::field_transition_runtime::{FieldTransition, PartyWeaponPreload};
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(7, 0, None, 0)? else {
        panic!()
    };
    for (state, held) in [(1, false), (3, true)] {
        world.field_transition = Some(FieldTransition {
            state,
            staged_map: Some(49),
            fade_seen_held: true,
            attach_data_held: held,
        });
        world.field_transition_flags = vec![(99, true)];
        world.field_party_weapon_preloads[0] = PartyWeaponPreload {
            character: 7,
            weapons: [20, 10],
        };
        let original = world.seeded_digest("checkpoint".into());
        let saved = WorldState::capture(&world);
        world.field_transition = None;
        assert_ne!(world.seeded_digest("checkpoint".into()), original);
        world.field_transition_flags.clear();
        world.field_party_weapon_preloads = Default::default();
        saved.restore(&mut world)?;
        assert_eq!(world.field_transition, saved.field_transition);
        assert_eq!(world.field_transition_flags, [(99, true)]);
        assert_eq!(world.field_party_weapon_preloads[0].weapons, [20, 10]);
        assert_eq!(world.seeded_digest("checkpoint".into()), original);
        if state == 1 {
            world.run_field_transition(&mut Assets, id, 7, |_, _, _| Ok(true))?;
            assert_eq!(world.field_transition.unwrap().state, 5);
            assert!(world.model_resources.fast());
        }
    }
    Ok(())
}

#[test]
fn absent_background_refuses_all_trigger_actions() -> io::Result<()> {
    struct ScriptAssets(u32);
    impl EventAssets for ScriptAssets {
        fn event_script(&mut self, _: i32, _: u32) -> io::Result<Option<Arc<[u8]>>> {
            Ok(Some(
                [0x01445645u32, 0, 0, 0x00000103, self.0, 0]
                    .into_iter()
                    .flat_map(u32::to_le_bytes)
                    .collect::<Vec<_>>()
                    .into(),
            ))
        }
    }
    for flags in [1u32, 2, 4] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let mut assets = ScriptAssets(10 | (flags << 16));
        let mut host = WorldHost {
            world: &mut world,
            assets: &mut assets,
        };
        assert_eq!(host.resolve_background_object(None), Some(0));
        let mut interpreter =
            Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
        interpreter.context.build = GameBuild::Usa;
        interpreter.set_script_number(&mut host, 1, 42, 0, 0, 0.)?;
        interpreter.run(&mut host)?;
        assert!(
            interpreter
                .slot(0)
                .unwrap()
                .triggers
                .iter()
                .all(Option::is_none)
        );
    }
    Ok(())
}

#[test]
fn talk_same_pointer_preserves_original_identity_even_when_active() {
    use super::talk_resources::{SlotSource, TalkResources};
    for active in [false, true] {
        let mut talk = TalkResources::default();
        let bytes: Arc<[u8]> = vec![0; 32].into();
        assert!(talk.attach_ready(0, 22, bytes.clone()).is_some());
        if active {
            assert!(talk.open_window(0));
        }
        let result = talk.attach_ready(0, 196630, bytes.clone()).unwrap();
        assert!(!result.had_file && !result.closed_window);
        assert!(matches!(
            talk.slot(0).unwrap().source,
            SlotSource::Attached { identity: 22 }
        ));
        if active {
            assert!(talk.attach_ready(0, 22, vec![0; 32].into()).is_none());
        }
    }
}

#[test]
fn action_replacement_runs_the_same_cleanup_as_explicit_detach() -> io::Result<()> {
    for replacement in [true, false] {
        use crate::{character_files::SourceSpan, interpreter::ScriptSlot, world::WorldHost};
        use std::sync::Arc;
        struct ActionAssets;
        impl EventAssets for ActionAssets {
            fn character_file_source_owned(&self) -> bool {
                true
            }
            fn character_file_span(
                &mut self,
                _: u16,
                _: u8,
                list: u16,
            ) -> std::io::Result<Option<SourceSpan>> {
                Ok((list == 3).then_some(SourceSpan {
                    disk: 1207,
                    offset: 64,
                    length: 24,
                }))
            }
        }
        fn slot(index: usize, mode: u8, words: Vec<u32>) -> ScriptSlot {
            let empty =
                Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
            let mut slot = empty.slot(index).unwrap().clone();
            slot.defaults.status = mode;
            slot.defaults.character = 1141;
            slot.defaults.variant = 7;
            slot.script_number = 20 + index as u32;
            slot.cursor = crate::script::Cursor(Some(12));
            slot.payload = Some(Arc::from(
                words
                    .into_iter()
                    .flat_map(u32::to_le_bytes)
                    .collect::<Vec<_>>(),
            ));
            slot
        }
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        let CreateOutcome::Created(id) = world.actors.create(1141, 7, None, 0)? else {
            panic!()
        };
        let mut interpreter =
            Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
        interpreter.context.build = GameBuild::Usa;
        *interpreter.slot_mut(1).unwrap() = slot(
            1,
            1,
            vec![0x01445645, 0, 0, 0x80010320, 1141 | (7 << 16), 2, 3, 0xf],
        );
        interpreter.step_process(
            &mut WorldHost {
                world: &mut world,
                assets: &mut ActionAssets,
            },
            1,
        )?;
        let key = crate::character_files::CharacterFileKey::action(1141, 3);

        let mut cleanup = vec![
            0x01445645, 0, 0, 0xb00000f0, 0x100000f0, 0x700000f0, 0x80000314, 0xf11, 80, 1, 0,
        ];
        cleanup[2] = cleanup.len() as u32;
        cleanup.extend([3, 3, 4, 5]);
        *interpreter.slot_mut(0).unwrap() = slot(0, 2, cleanup);
        world.actors.get_mut(id).unwrap().movement.straight_move(
            crate::movement::straight_set_param([1., 0., 0., 1.], None, None, None, 10.),
        );
        let words = if replacement {
            vec![0x01445645, 0, 0, 0x80010320, 1141 | (7 << 16), 2, 0, 0xf]
        } else {
            vec![0x01445645, 0, 0, 0x80010221, 1141 | (7 << 16), 4, 0xf]
        };
        *interpreter.slot_mut(1).unwrap() = slot(1, 1, words);
        let result = interpreter.step_process(
            &mut WorldHost {
                world: &mut world,
                assets: &mut ActionAssets,
            },
            1,
        );
        result?;
        assert!(world.character_files.node(key).is_none());
        assert!(!interpreter.slot(0).unwrap().live());
        assert_eq!(interpreter.values.global[80], 1);
        assert_eq!(world.actors.get(id).unwrap().movement.state(), 0);
    }
    Ok(())
}

#[test]
fn held_confirm_does_not_interrupt_native_wait() -> io::Result<()> {
    use crate::message::{
        FixedPitch, MessagePacket, PAD_CONFIRM, PadInput, PageStyle, TalkConfig, TalkRuntime,
    };
    let mut raw = Vec::new();
    for v in [1u32, 1] {
        raw.extend(v.to_le_bytes());
    }
    for v in [1u16, 0] {
        raw.extend(v.to_le_bytes());
    }
    // Sentence, speed256, glyph96, interruptible wait60, End.
    raw.extend([
        15, 37, 0, 0, 1, 0, 7, 16, 0, 1, 96, 0, 15, 32, 60, 0, 3, 0, 15, 0,
    ]);
    let packet = MessagePacket::parse(0, &raw, PageStyle::default(), 65536)?;
    let mut original = TalkRuntime::new(TalkConfig::default());
    assert!(original.start(&packet));
    for _ in 0..3 {
        original.step(&packet, &FixedPitch, PadInput::none())?;
    }

    assert_eq!(original.snapshot(3).wait_remaining, 58.);
    let mut held = original.clone();
    held.step(
        &packet,
        &FixedPitch,
        PadInput {
            trigger: 0,
            held: PAD_CONFIRM,
            ..PadInput::none()
        },
    )?;
    assert!(held.waiting());
    assert_eq!(held.snapshot(4).wait_remaining, 57.);
    let mut pressed = original;
    pressed.step(&packet, &FixedPitch, PadInput::press())?;
    assert!(!pressed.waiting());
    Ok(())
}

#[test]
fn detach_uses_retained_vibration_descriptor_in_strict_and_preview() -> io::Result<()> {
    use crate::vibration::{MotorPair, VibDescriptor, VibState};

    for accuracy in [
        crate::accuracy::AccuracyPolicy::Strict,
        crate::accuracy::AccuracyPolicy::Preview,
    ] {
        for matching in [false, true] {
            let mut world = World::new(
                GameBuild::Usa,
                PlaybackPolicy {
                    accuracy,
                    ..Default::default()
                },
            );
            let CreateOutcome::Created(id) = world.actors.create(7, 2, None, 0)? else {
                panic!()
            };
            world.map.displayed = Some(320);
            // A historical command count cannot stand in for the retained owner.
            world.stats.family_seen[family_index(CommandFamily::Vibration)] = 1;
            world.vibration.player.descriptor = VibDescriptor {
                kind: 1,
                identity: 7,
                variant: if matching { 2 } else { 3 },
            };
            world.vibration.set_option(true);
            world.vibration.direct_play(10, 200, 0);
            world.vibration.run(1.0)?;
            let prior_vibration = world.vibration.clone();
            world.actors.get_mut(id).unwrap().movement.straight_move(
                crate::movement::straight_set_param([1., 0., 0., 1.], None, None, None, 10.),
            );
            let mut interpreter =
                Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
            world.stop_character_for_detach_with_scripts(
                &mut Assets,
                Some(&mut interpreter),
                id,
            )?;
            assert_eq!(world.actors.get(id).unwrap().movement.state(), 0);
            if matching {
                assert_eq!(world.vibration.player.state, VibState::Stopped);
                assert_eq!(world.vibration.requested_pair(), MotorPair::default());
            } else {
                assert_eq!(world.vibration, prior_vibration);
            }
            assert!(
                !world
                    .diagnostics()
                    .iter()
                    .any(|diagnostic| diagnostic.code == "accuracy.preview.fallback")
            );
        }
    }
    Ok(())
}

mod talk_identity {
    use crate::{
        actors::CreateOutcome,
        flags::EventFlags,
        interpreter::{Interpreter, ScriptSlot},
        message::{AttachMode, MessageAsset},
        rng::EngineRandom,
        world::{EventAssets, PlaybackPolicy, World, WorldHost},
    };
    use lycoris_core::GameBuild;
    use std::{io, sync::Arc};
    struct Assets {
        file: Arc<[u8]>,
    }
    impl EventAssets for Assets {
        fn message_asset(
            &mut self,
            _mode: AttachMode,
            _file: i32,
            _script: u32,
            _map: Option<u32>,
            _character: (u16, u16),
            _packet: u16,
        ) -> io::Result<Option<MessageAsset>> {
            let mut a = MessageAsset::packet_only(Arc::from(&self.file[0x1c..]));
            a.resource_bytes = Some(self.file.clone());
            Ok(Some(a))
        }
    }
    fn slot(words: Vec<u32>) -> ScriptSlot {
        let empty = Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
        let mut s = empty.slot(1).unwrap().clone();
        s.defaults.status = 1;
        s.defaults.character = 99;
        s.script_number = 7;
        s.cursor = crate::script::Cursor(Some(12));
        s.payload = Some(
            words
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>()
                .into(),
        );
        s
    }
    #[test]
    fn character_talk_number_identity_preserves_native_detach_asymmetry() -> io::Result<()> {
        let mut file = vec![0u8; 0x1c];
        file[..4].copy_from_slice(b"RMF1");
        file[4..8].copy_from_slice(&200u32.to_le_bytes());
        file[0x10..0x14].copy_from_slice(&1u32.to_le_bytes());
        file[0x18..0x1c].copy_from_slice(&0x1cu32.to_le_bytes());
        file.extend([1u32, 0].into_iter().flat_map(u32::to_le_bytes));
        file.extend([15, 37, 0, 0, 1, 0, 96, 0, 15, 32, 255, 255, 1, 0, 0, 0]);
        let mut assets = Assets { file: file.into() };
        for detach_variant in [0u32, 3] {
            let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
            for variant in [0, 3] {
                assert!(matches!(
                    world.actors.create(22, variant, None, 0)?,
                    CreateOutcome::Created(_)
                ));
            }
            let mut i =
                Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
            i.context.build = GameBuild::Usa;
            *i.slot_mut(1).unwrap() =
                slot(vec![0x01445645, 0, 0, 0x00030289, 22 | (3 << 16), 0, 0]);
            i.step_process(
                &mut WorldHost {
                    world: &mut world,
                    assets: &mut assets,
                },
                1,
            )?;
            assert!(matches!(
                world.talk_resources.slot(0).unwrap().source,
                crate::world::talk_resources::SlotSource::Attached { identity: 22 }
            ));

            *i.slot_mut(1).unwrap() = slot(vec![
                0x01445645,
                0,
                0,
                0x00010221,
                22 | (detach_variant << 16),
                4,
                0,
            ]);
            i.step_process(
                &mut WorldHost {
                    world: &mut world,
                    assets: &mut assets,
                },
                1,
            )?;
            assert_eq!(world.talk_resources.slot(0).is_some(), detach_variant == 3);
            assert_eq!(world.talk.runtime.window_open(), detach_variant == 3);
        }
        Ok(())
    }
}
