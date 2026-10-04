//! Native Command 14 selector 11 bit ownership and reset.
use lycoris_engine::world::system_parameters::SystemParameterState;

#[test]
fn selector_11_sets_and_reads_only_bit_five() {
    for original in 0u8..=u8::MAX {
        for value in [0, 1, u32::MAX] {
            let mut state = SystemParameterState::from_app_flags_177(original);
            assert_eq!(state.store_11(value), 0);
            assert_eq!(state.read_11(), u32::from(value != 0));
            assert_eq!(state.app_flags_177() & !0x20, original & !0x20);
        }
    }
}

#[test]
fn selector_11_survives_copy_and_reset_parameter_clears_it() {
    let mut state = SystemParameterState::from_app_flags_177(0xA5);
    let checkpoint_copy = state;
    assert_eq!(checkpoint_copy.read_11(), 1);
    state.reset_parameter();
    assert_eq!(state.app_flags_177(), 0);
    assert_eq!(state.read_11(), 0);
    assert_eq!(checkpoint_copy.app_flags_177(), 0xA5);
}

use lycoris_engine::{
    command_14::{Command14State, Operand, Operator, run},
    event_values::{EventValues, ScriptValues},
    flags::EventFlags,
};

#[test]
fn native_inert_system_stores_do_not_report_missing_effects() {
    let mut flags = EventFlags::from_words([0; 256]);
    let mut values = EventValues { global: [0; 256] };
    let mut locals = ScriptValues {
        local: [0; 10],
        mode: 0,
    };
    let mut float_slot = [0; 4];
    let mut angle_slot = [0; 4];
    let mut state = Command14State {
        flags: &mut flags,
        values: &mut values,
        locals: &mut locals,
        float_slot: &mut float_slot,
        angle_slot: &mut angle_slot,
    };
    // Each native body returns zero when isGet is zero. Assign never
    // needs to read the destination first.
    for code in [2, 3, 4, 5, 6, 7, 8, 9, 10, 12, 13, 14] {
        let outcome = run(
            Operator::Assign,
            Operand::SystemParameter { code },
            Operand::SystemParameter { code },
            Operand::Immediate { value: 0xDEAD_BEEF },
            &mut state,
            || Ok(0),
        )
        .expect("pure assignment must evaluate");
        assert!(outcome.gaps.is_empty(), "selector {code} is an inert store");
        assert!(!outcome.stored, "selector {code} writes nothing");
    }
}

#[test]
fn world_host_selector_11_roundtrip_survives_checkpoint() -> std::io::Result<()> {
    use lycoris_core::GameBuild;
    use lycoris_engine::{
        checkpoint::WorldState,
        interpreter::ScriptHost,
        world::{NoAssets, PlaybackPolicy, World, WorldHost},
    };

    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.system_parameters = SystemParameterState::from_app_flags_177(0x84);
    let mut assets = NoAssets;
    {
        let mut host = WorldHost {
            world: &mut world,
            assets: &mut assets,
        };
        assert_eq!(host.system_parameter(11, None), Some(0));
        assert_eq!(host.system_parameter(11, Some(0x8000_0000)), Some(0));
        assert_eq!(host.system_parameter(11, None), Some(1));
    }
    assert_eq!(world.system_parameters.app_flags_177(), 0xA4);
    let checkpoint = WorldState::capture(&world);
    let before_digest = world.seeded_digest("same snapshot".to_string());
    {
        let mut host = WorldHost {
            world: &mut world,
            assets: &mut assets,
        };
        assert_eq!(host.system_parameter(11, Some(0)), Some(0));
        assert_eq!(host.system_parameter(11, None), Some(0));
    }
    assert_ne!(
        world.seeded_digest("same snapshot".to_string()),
        before_digest
    );
    checkpoint.restore(&mut world)?;
    assert_eq!(world.system_parameters.app_flags_177(), 0xA4);
    assert_eq!(
        world.seeded_digest("same snapshot".to_string()),
        before_digest
    );
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut assets,
    };
    assert_eq!(host.system_parameter(11, None), Some(1));
    Ok(())
}

#[test]
fn selector_5_follows_authored_command_16_and_restored_preparation() -> std::io::Result<()> {
    use lycoris_core::GameBuild;
    use lycoris_engine::{
        accuracy::AccuracyPolicy,
        checkpoint::WorldState,
        commands::{
            DecodedCommand,
            request::{BattleCommand, EngineRequest, RequestOrigin},
        },
        interpreter::ScriptHost,
        world::{NoAssets, PlaybackPolicy, World, WorldHost},
    };

    fn setup(option: u32) -> EngineRequest {
        EngineRequest::Battle(BattleCommand {
            origin: RequestOrigin {
                tick: 1,
                slot: 0,
                mode: 0,
                script: 0,
            },
            command: DecodedCommand {
                offset: 0,
                header: 0x8000_0616,
                opcode: 0x16,
                argument: 0,
                operand_count: 6,
                keep_going: true,

                operands: vec![0x001c_016e, option, 0, 0, 0, 0],
            },
        })
    }
    let mut policy = PlaybackPolicy::default();
    policy.accuracy = AccuracyPolicy::Preview;
    let mut world = World::new(GameBuild::Usa, policy);
    let mut assets = NoAssets;
    {
        let mut host = WorldHost {
            world: &mut world,
            assets: &mut assets,
        };
        assert_eq!(host.system_parameter(5, None), None);
    }
    world.execute(&mut assets, setup(1))?;
    {
        let mut host = WorldHost {
            world: &mut world,
            assets: &mut assets,
        };
        assert_eq!(host.system_parameter(5, None), Some(1));
    }
    let checkpoint = WorldState::capture(&world);
    world.execute(&mut assets, setup(0))?;
    {
        let mut host = WorldHost {
            world: &mut world,
            assets: &mut assets,
        };
        assert_eq!(host.system_parameter(5, None), Some(0));
    }
    checkpoint.restore(&mut world)?;
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut assets,
    };
    assert_eq!(host.system_parameter(5, None), Some(1));
    Ok(())
}

#[test]
fn authored_command_14_system_store_and_reads_reach_global_and_local_values() -> std::io::Result<()>
{
    use crate::common::{evd, header};
    use lycoris_core::GameBuild;
    use lycoris_engine::{
        accuracy::AccuracyPolicy,
        interpreter::{Interpreter, ScriptHost},
        rng::EngineRandom,
        world::{EventAssets, PlaybackPolicy, World, WorldHost},
    };
    use std::sync::Arc;

    struct OneScript(Arc<[u8]>);
    impl EventAssets for OneScript {
        fn event_script(&mut self, _: i32, _: u32) -> std::io::Result<Option<Arc<[u8]>>> {
            Ok(Some(self.0.clone()))
        }
    }
    let control = |destination: u32, source: u32| (destination << 4) | (source << 8);
    let script = evd(&[
        0,
        0,
        header(0x14, 3, 0, true),
        control(3, 15),
        11,
        1,
        header(0x14, 3, 0, true),
        control(1, 3),
        7,
        11,
        header(0x14, 3, 0, true),
        control(1, 3),
        1000,
        11,
        header(0x14, 3, 0, true),
        control(3, 15),
        11,
        0,
        header(0x14, 3, 0, true),
        control(1, 3),
        8,
        11,
        // Selector0 store reaches the live display option and its presentation
        // scale consumer, after the bit5 assertions above.
        header(0x14, 3, 0, true),
        control(3, 15),
        0,
        1,
        header(0xff, 0, 0, false),
    ]);
    let mut assets = OneScript(Arc::from(script));
    let mut policy = PlaybackPolicy::default();
    policy.accuracy = AccuracyPolicy::Strict;
    let mut world = World::new(GameBuild::Usa, policy);
    let mut interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    interpreter.context.build = GameBuild::Usa;
    {
        let mut host = WorldHost {
            world: &mut world,
            assets: &mut assets,
        };
        interpreter.set_script_number(&mut host, 1, 42, 0, 0, 0.0)?;
        interpreter.run(&mut host)?;
        assert_eq!(host.system_parameter(11, None), Some(0));
        assert_eq!(host.system_parameter(0, None), Some(1));
    }
    assert_eq!(interpreter.values.global[7], 1);
    assert_eq!(interpreter.values.global[8], 0);
    assert_eq!(interpreter.slot(0).expect("script slot").values.local[0], 1);
    assert_eq!(world.system_parameters.app_flags_177() & 0x20, 0);
    assert!(world.display_option().widescreen());
    assert!(world.display_option().overlay_horizontal_scale() < 1.0);
    Ok(())
}
