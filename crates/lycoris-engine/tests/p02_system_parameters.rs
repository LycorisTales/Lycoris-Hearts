//! Command 0x14 selector 11 bit ownership and reset.
use lycoris_engine::world::system_parameters::SystemParameterState;

use lycoris_engine::flags::EventFlags;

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
fn analog_system_codes_read_the_retained_stick_words() {
    use lycoris_core::GameBuild;
    use lycoris_engine::{
        interpreter::ScriptHost,
        world::{NoAssets, PlaybackPolicy, World, WorldHost},
    };
    // System parameter codes 7..10 read the warp axis pair, then the right
    // stick axis pair.
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.warp_axis = [-45, 12];
    world.right_stick_axis = [90, -3];
    let mut assets = NoAssets;
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut assets,
    };
    let reads: Vec<_> = (7..=10)
        .map(|code| host.system_parameter(code, None))
        .collect();
    assert_eq!(
        reads,
        [-45i32, 12, 90, -3].map(|word| Some(word as u32)).to_vec()
    );
    assert_eq!(host.system_parameter(9, Some(5)), Some(0));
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
