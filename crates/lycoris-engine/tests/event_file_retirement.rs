use crate::common::{self, header};
use lycoris_core::GameBuild;
use lycoris_engine::{
    accuracy::AccuracyPolicy,
    checkpoint::WorldState,
    flags::EventFlags,
    interpreter::Interpreter,
    rng::EngineRandom,
    world::{EventAssets, PlaybackPolicy, World, WorldHost},
};
use std::{collections::BTreeMap, io, sync::Arc};

#[derive(Default)]
struct Files {
    scripts: BTreeMap<(i32, u32), Arc<[u8]>>,
}
impl EventAssets for Files {
    fn event_script(&mut self, file: i32, script: u32) -> io::Result<Option<Arc<[u8]>>> {
        Ok(self.scripts.get(&(file, script)).cloned())
    }
    fn script_file_ready(&mut self, _: i32) -> io::Result<Option<bool>> {
        Ok(Some(true))
    }
}
fn evd(words: &[u32]) -> Arc<[u8]> {
    Arc::from(common::evd(words))
}
fn forever() -> Arc<[u8]> {
    evd(&[0, 0, header(2, 1, 0, false), 0x00ff_fffe])
}
fn replacement_loader(file: u32, table: u8) -> Arc<[u8]> {
    evd(&[
        0,
        0,
        header(6, 1, table, true),
        file,
        header(4, 1, 1, true),
        1,
        header(0, 0, 0, false),
    ])
}
fn setup(accuracy: AccuracyPolicy) -> (World, Files, Interpreter) {
    let mut world = World::new(
        GameBuild::Usa,
        PlaybackPolicy {
            accuracy,
            ..Default::default()
        },
    );
    world.event_file = Some(800);
    let mut files = Files::default();

    files.scripts.insert(
        (800, 4),
        evd(&[
            0,
            0,
            header(0xff, 0, 0, false),
            header(0xff, 0, 0, false),
            header(0xff, 0, 0, false),
            header(0x10, 1, 0, false),
            0,
            header(0, 0, 0, false),
        ]),
    );
    files.scripts.insert(
        (416, 1),
        evd(&[
            1,
            0,
            header(0x10, 1, 0, false),
            0x0001_0000,
            header(2, 1, 0, false),
            0x00ff_fffe,
        ]),
    );
    files.scripts.insert((800, 1), forever());
    files.scripts.insert((0x8000 | 416, 1), forever());
    let interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    (world, files, interpreter)
}
fn run(
    world: &mut World,
    files: &mut Files,
    interpreter: &mut Interpreter,
    tick: u64,
) -> io::Result<()> {
    world.set_tick(tick);
    interpreter.run(&mut WorldHost {
        world,
        assets: files,
    })?;
    Ok(())
}

#[test]
fn replacement_retires_old_control_owner_and_preserves_deferred_new_event_in_both_policies()
-> io::Result<()> {
    for accuracy in [AccuracyPolicy::Strict, AccuracyPolicy::Preview] {
        let (mut world, mut files, mut scripts) = setup(accuracy);
        scripts.flags.set(0, true);
        scripts.set_script_number(
            &mut WorldHost {
                world: &mut world,
                assets: &mut files,
            },
            1,
            4,
            0,
            0,
            0.0,
        )?;
        scripts.set_prepared_script_number(
            &mut WorldHost {
                world: &mut world,
                assets: &mut files,
            },
            replacement_loader(416, 0),
            3,
            0,
            0,
            0,
            0.0,
        )?;
        run(&mut world, &mut files, &mut scripts, 1)?;
        assert!(
            !scripts
                .slots()
                .iter()
                .any(|s| s.live() && s.mode() == 1 && s.script_number == 4)
        );
        assert!(
            scripts
                .slots()
                .iter()
                .any(|s| s.live() && s.script_number == 1 && s.defaults.status & 0x40 != 0)
        );
        assert_eq!(world.script_files.loaded[0], Some(416));
        for tick in 2..9 {
            run(&mut world, &mut files, &mut scripts, tick)?;
        }
        assert!(
            scripts.flags.get(0),
            "retired800/4 must never clear416/1's control flag"
        );
    }
    Ok(())
}

#[test]
fn same_file_request_keeps_running_event_and_cancels_only_preceding_reservations() -> io::Result<()>
{
    let (mut world, mut files, mut scripts) = setup(AccuracyPolicy::Strict);
    files.scripts.insert((800, 4), forever());
    let old = scripts
        .set_script_number(
            &mut WorldHost {
                world: &mut world,
                assets: &mut files,
            },
            1,
            4,
            0,
            0,
            0.0,
        )?
        .slot
        .unwrap();
    scripts.load_script_file(
        &mut WorldHost {
            world: &mut world,
            assets: &mut files,
        },
        416,
    )?;
    let pending = scripts
        .set_script_number(
            &mut WorldHost {
                world: &mut world,
                assets: &mut files,
            },
            1,
            1,
            0,
            0,
            0.0,
        )?
        .slot
        .unwrap();
    assert_ne!(pending, old);
    scripts.load_script_file(
        &mut WorldHost {
            world: &mut world,
            assets: &mut files,
        },
        800,
    )?;
    assert!(!scripts.slots()[pending].live());
    run(&mut world, &mut files, &mut scripts, 1)?;
    assert!(scripts.slots()[old].live());
    assert_eq!(world.script_files.loaded[0], Some(800));
    Ok(())
}

#[test]
fn replacement_executes_native_kind7_cleanup_and_preserves_map_slots() -> io::Result<()> {
    let (mut world, mut files, mut scripts) = setup(AccuracyPolicy::Strict);
    files.scripts.insert(
        (800, 4),
        evd(&[
            0,
            9,
            header(2, 1, 0, false),
            0x00ff_fffe,
            header(0xf0, 0, 0, true) | (7 << 28),
            header(0x10, 1, 0, false),
            22,
            header(0, 0, 0, false),
            1,
            5,
        ]),
    );
    scripts.flags.set(22, true);
    scripts.set_script_number(
        &mut WorldHost {
            world: &mut world,
            assets: &mut files,
        },
        1,
        4,
        0,
        0,
        0.0,
    )?;
    let map = scripts
        .set_prepared_script_number(
            &mut WorldHost {
                world: &mut world,
                assets: &mut files,
            },
            forever(),
            3,
            298,
            0,
            0,
            0.0,
        )?
        .slot
        .unwrap();
    scripts.load_script_file(
        &mut WorldHost {
            world: &mut world,
            assets: &mut files,
        },
        416,
    )?;
    run(&mut world, &mut files, &mut scripts, 1)?;
    assert!(!scripts.flags.get(22));
    assert!(scripts.slots()[map].live());
    Ok(())
}

#[test]
fn bank_switch_inside_run_waits_for_captured_row_then_retires_even_cached_resource()
-> io::Result<()> {
    let (mut world, mut files, mut scripts) = setup(AccuracyPolicy::Strict);
    world.script_files.seed(world.event_file);
    world.script_files.loaded[1] = Some(0x8000 | 416);
    scripts.set_script_number(
        &mut WorldHost {
            world: &mut world,
            assets: &mut files,
        },
        1,
        4,
        0,
        0,
        0.0,
    )?;
    scripts.set_prepared_script_number(
        &mut WorldHost {
            world: &mut world,
            assets: &mut files,
        },
        replacement_loader(416, 1),
        3,
        0,
        0,
        0,
        0.0,
    )?;
    run(&mut world, &mut files, &mut scripts, 1)?;
    assert!(world.script_files.pending());
    assert!(
        scripts
            .slots()
            .iter()
            .any(|s| s.live() && s.mode() == 1 && s.script_number == 4)
    );
    run(&mut world, &mut files, &mut scripts, 2)?;
    assert!(!world.script_files.pending());
    assert!(
        !scripts
            .slots()
            .iter()
            .any(|s| s.live() && s.mode() == 1 && s.script_number == 4)
    );
    Ok(())
}

#[test]
fn script_file_ownership_survives_checkpoint_and_global_script_halt() -> io::Result<()> {
    let (mut world, mut files, mut scripts) = setup(AccuracyPolicy::Strict);
    scripts.set_script_number(
        &mut WorldHost {
            world: &mut world,
            assets: &mut files,
        },
        1,
        4,
        0,
        0,
        0.0,
    )?;
    scripts.load_script_file(
        &mut WorldHost {
            world: &mut world,
            assets: &mut files,
        },
        416,
    )?;
    let saved = WorldState::capture(&world);
    world.script_files = Default::default();
    saved.restore(&mut world)?;
    assert_eq!(world.script_files.requested, [Some(416), None]);
    world.clock_environment.scripts_halted = true;
    run(&mut world, &mut files, &mut scripts, 1)?;
    assert!(!world.script_files.pending());
    assert!(!scripts.slots().iter().any(|s| s.live() && s.mode() == 1));
    Ok(())
}

#[test]
fn literal_zero_cancels_queued_load_without_replacing_loaded_file() -> io::Result<()> {
    for accuracy in [AccuracyPolicy::Strict, AccuracyPolicy::Preview] {
        let (mut world, mut files, mut scripts) = setup(accuracy);
        files.scripts.insert((800, 4), forever());
        let old = scripts
            .set_script_number(
                &mut WorldHost {
                    world: &mut world,
                    assets: &mut files,
                },
                1,
                4,
                0,
                0,
                0.0,
            )?
            .slot
            .unwrap();
        scripts.load_script_file(
            &mut WorldHost {
                world: &mut world,
                assets: &mut files,
            },
            416,
        )?;
        let pending = scripts
            .set_script_number(
                &mut WorldHost {
                    world: &mut world,
                    assets: &mut files,
                },
                1,
                1,
                0,
                0,
                0.0,
            )?
            .slot
            .unwrap();
        scripts.load_script_file(
            &mut WorldHost {
                world: &mut world,
                assets: &mut files,
            },
            0,
        )?;
        assert!(!scripts.slots()[pending].live());
        assert!(!world.script_files.pending());
        assert_eq!(world.event_file, Some(800));
        assert_eq!(world.event_file_ready_tick, 0);
        run(&mut world, &mut files, &mut scripts, 1)?;
        assert!(scripts.slots()[old].live());
        assert_eq!(world.script_files.loaded[0], Some(800));
    }
    Ok(())
}
