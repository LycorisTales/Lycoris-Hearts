use super::*;

#[test]
#[ignore = "requires original USA data in LYCORIS_GAME_PATH"]
fn original_usa_title_unused_fog_reader_and_bound_740_reader_stay_distinct() -> io::Result<()> {
    use lycoris_engine::world::background_global::EnvironmentPhases;
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH is required"))?;
    let (mut assets, build, _) = SourceAssets::open(std::path::Path::new(&path))?;
    assert_eq!(build, lycoris_core::GameBuild::Usa);
    for map in [990, 740] {
        assets.prepare_map_load(map)?;
    }
    let mut phases = EnvironmentPhases {
        background: 33.0,
        ambient: 0.0,
        flare_glare: 0.0,
        fog_distance: 33.0,
        fog_colour_controls: None,
    };
    assets.admit_background_environment(990, phases, false)?;
    assert_eq!(
        assets.sample_map_fog_colour_at_optional_frame(990, None)?,
        None
    );
    assert!(
        assets
            .admit_background_environment(740, phases, false)
            .unwrap_err()
            .to_string()
            .contains("GetPlayingAnimationFrame(0)")
    );
    assert!(
        assets
            .sample_map_fog_colour_at_optional_frame(740, None)
            .unwrap_err()
            .to_string()
            .contains("GetPlayingAnimationFrame(0)")
    );
    phases.fog_colour_controls = Some(35.0);
    assets.admit_background_environment(740, phases, false)?;
    assert!(
        assets
            .sample_map_fog_colour_at_optional_frame(740, Some(35.0))?
            .is_some()
    );
    Ok(())
}

#[test]
#[ignore = "requires original USA data in LYCORIS_GAME_PATH"]
fn original_usa_4c_163_and_754_pairs_use_prepared_primary_owner_without_source_reads()
-> io::Result<()> {
    use lycoris_engine::{
        accuracy::AccuracyPolicy,
        background::{BackgroundSlot, BackgroundSlots},
        commands::{
            DecodedCommand,
            request::{BackgroundCommand, RequestOrigin},
        },
        interpreter::ScriptHost,
        world::{
            MapResource, PlaybackPolicy, World, WorldHost,
            background_global::{self, PreparedRbad},
        },
    };
    struct NoReads;
    impl lycoris_formats::source::AssetSource for NoReads {
        fn revision(&self) -> io::Result<lycoris_formats::revision::SourceRevision> {
            panic!("4C must not scan source")
        }
        fn indices(&self) -> Vec<lycoris_core::DiskIndex> {
            panic!("4C must not enumerate source")
        }
        fn size(&self, _: lycoris_core::DiskIndex) -> io::Result<u64> {
            panic!("4C must not query source")
        }
        fn read_range(&self, _: lycoris_core::DiskIndex, _: u64, _: u64) -> io::Result<Vec<u8>> {
            panic!("4C must not read source")
        }
    }
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH is required"))?;
    for (map, offset, fallback, script_len, script_sha, raw_sha) in [
        (
            163,
            304,
            388,
            816,
            "e1e84db033b003a98880b98d20cecb00bf397bf24d34cfabd53c52f0c95518c6",
            "d02c023af762f18b51c3ad6529f8eee1827dcbefaede5f3577214cfbee9689ed",
        ),
        (
            754,
            448,
            503,
            3432,
            "7fecd48c90cc92febe48b76523a8ef1edf0e7aa4c93e833928e90e379f78c4f3",
            "e3c142933b8071354b9066d8bb72aee7a8ec4fefd6950afb99283acc5b9369b4",
        ),
    ] {
        let (mut assets, build, _) = SourceAssets::open(std::path::Path::new(&path))?;
        assert_eq!(build, lycoris_core::GameBuild::Usa);
        assert_eq!(assets.prepared_background_rbad(map)?, None);
        assets.prepare_map_load(map)?;
        let prepared = assets.prepared_background_rbad(map)?.unwrap();
        let PreparedRbad::Present(raw) = &prepared else {
            panic!("actual map{map} must have its exact RBAD")
        };
        assert_eq!(raw.flags_30, 0);
        assert_eq!(raw.initial_scratch, 0);
        let actual_hash: String = raw.sha256.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(actual_hash, raw_sha);
        let script = assets.map_script(map, 0)?.unwrap();
        assert_eq!(script.len(), script_len);
        let mut hash = lycoris_core::sha256::Sha256::new();
        hash.update(&script);
        assert_eq!(hash.finish_hex(), script_sha);
        let resource = MapResource {
            map,
            serial: 91,
            disk: Some(lycoris_core::DiskIndex(map + 206)),
        };
        let mut world = World::new(build, PlaybackPolicy::default());
        world.policy.accuracy = AccuracyPolicy::Strict;
        world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|i| BackgroundSlot {
            map: if i == 0 { map as u16 } else { 0 },
            status: if i == 0 { 4 } else { 0 },
            flags: 0,
            resource: (i == 0).then_some(resource),
        }));
        assert!(world.map.slots.attach_main(0));
        background_global::attach_owner(&mut world.map.background_globals, resource, &prepared)?;
        world.map.displayed = Some(map);
        assets.source = Box::new(NoReads);
        for (at, flags, value) in [(offset, 4, 0), (offset + 12, 8, fallback)] {
            let header = u32::from_le_bytes(script[at..at + 4].try_into().unwrap());
            let instruction = lycoris_formats::evd::Instruction {
                offset: at,
                header,
                operands: &script[at + 4..at + 12],
            };
            let command = DecodedCommand::from_instruction(&instruction)?;
            assert_eq!(header, 0x8000_024c);
            assert_eq!(command.operands, [flags, value]);
            let mut host = WorldHost {
                world: &mut world,
                assets: &mut assets,
            };
            assert_eq!(
                host.background_global_command(BackgroundCommand {
                    origin: RequestOrigin {
                        tick: 3,
                        slot: 0,
                        mode: 3,
                        script: 0
                    },
                    command,
                })?,
                0
            );
        }
        assert_eq!(world.application.battle_fallback_map, fallback as u16);
        assert_eq!(
            world.map.background_globals[&91].phase_offset.to_bits(),
            0.0f32.to_bits()
        );
        for ticks in [0, 43563, 87126, 130689] {
            world.map.world_clock.set_counter(0, ticks);
            let phases = world.map.environment_phases()?.unwrap();
            assets.admit_background_environment(map, phases, false)?;
            assert_eq!(
                assets.prepared_background_rbad(map)?,
                Some(prepared.clone())
            );
        }
    }
    Ok(())
}
#[test]
#[ignore = "requires original USA data in LYCORIS_GAME_PATH"]
fn original_usa_cave_installs_authored_fog_colour_from_prepared_bundle() -> io::Result<()> {
    struct NoReads;
    impl lycoris_formats::source::AssetSource for NoReads {
        fn revision(&self) -> io::Result<lycoris_formats::revision::SourceRevision> {
            panic!("map installation must not rescan source revision")
        }
        fn indices(&self) -> Vec<lycoris_core::DiskIndex> {
            panic!("map installation must not enumerate source")
        }
        fn size(&self, _: lycoris_core::DiskIndex) -> io::Result<u64> {
            panic!("map installation must not query source size")
        }
        fn read_range(&self, _: lycoris_core::DiskIndex, _: u64, _: u64) -> io::Result<Vec<u8>> {
            panic!("map installation must not read source")
        }
    }
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH is required"))?;
    for passive in [false, true] {
        let (mut assets, build, _) = SourceAssets::open(std::path::Path::new(&path))?;
        assert_eq!(build, lycoris_core::GameBuild::Usa);
        assert_eq!(
            assets.map_environment_colour(761).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        if passive {
            let archive =
                PreparedMapArchive::load_in_session(assets.source.as_ref(), 761, 32 * 1024 * 1024)?;
            let (bundle, report) =
                PreparedMapBundle::prepare(761, archive.as_ref(), &mut || false)?;
            bundle.validate(&report)?;
            bundle.install(&mut assets)?;
        } else {
            assets.prepare_map_load(761)?;
        }
        // All calls below must use the prepared bundle, including its
        // explicit absence of slot-4 FogColor in this indoor map.
        assets.source = Box::new(NoReads);
        assert_eq!(assets.map_environment_colour(761)?, Some(0x101617));
        assert_eq!(assets.sample_map_fog_colour(761, 0)?, None);
        assert_eq!(assets.sample_map_fog_colour(761, 172_717_980)?, None);
    }
    Ok(())
}

#[test]
fn original_usa_passive_terrain_never_contains_a_live_owners_mutations() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        return Ok(());
    };
    let (mut assets, _, _) = SourceAssets::open(std::path::Path::new(&path))?;
    assets.prepare_map_load(328)?;
    let resource = lycoris_engine::world::MapResource {
        map: 328,
        serial: 901,
        disk: None,
    };
    assets.select_field_landscape(resource, None)?;
    let authored = assets.landscapes[&328].as_ref().unwrap().states[0];
    let state = &mut assets
        .landscapes
        .get_mut(&328)
        .unwrap()
        .as_mut()
        .unwrap()
        .states[0];
    state.flags ^= 0x8000;
    state.origin[1] += 81.0;
    let mut runtime = lycoris_engine::world::field_landscape::Runtime::new(resource);
    assets.capture_field_landscape(&mut runtime)?;
    let passive = PreparedMapBundle::snapshot(&assets, 328);
    let copied = passive.landscapes[&328].as_ref().unwrap();
    assert_eq!(copied.states[0].flags, authored.flags);
    assert_eq!(copied.states[0].origin, authored.origin);
    assert!(copied.runtime_owner.is_none());
    for cold in [false, true] {
        if cold {
            assets.landscapes.remove(&328);
            passive.clone().install(&mut assets)?;
        }
        assets.reset_map_preparation();
        assets.select_field_landscape(resource, Some(&runtime))?;
        let restored = assets.landscapes[&328].as_ref().unwrap();
        assert_eq!(restored.states[0].flags, runtime.groups[0].flags);
        assert_eq!(restored.states[0].origin, runtime.groups[0].origin);
        let next = lycoris_engine::world::MapResource {
            serial: 902,
            ..resource
        };
        assets.select_field_landscape(next, None)?;
        assert_eq!(
            assets.landscapes[&328].as_ref().unwrap().states[0].origin,
            authored.origin
        );
    }
    Ok(())
}
#[test]
fn complete_bundle_upgrades_a_lazy_landscape_without_overwriting_live_state() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        return Ok(());
    };
    for asynchronous in [false, true] {
        let (mut assets, _, _) = SourceAssets::open(std::path::Path::new(&path))?;
        let cache = assets.landscape(328)?.expect("original map328 landscape");
        assert!(!cache.field_prepared);
        cache.states[0].flags |= 0x8000;
        let flags = cache.states[0].flags;
        let archive =
            PreparedMapArchive::load_in_session(assets.source.as_ref(), 328, 32 * 1024 * 1024)?;
        let (bundle, report) = if asynchronous {
            PreparedMapBundle::prepare(328, archive.as_ref(), &mut || false)?
        } else {
            PreparedMapBundle::prepare_missing(&assets, 328, archive.as_ref(), &mut || false)?
        };
        bundle.validate(&report)?;
        bundle.install(&mut assets)?;
        assert!(assets.map_bundle_ready(328));
        assert_eq!(
            assets.landscapes[&328].as_ref().unwrap().states[0].flags,
            flags
        );
    }
    Ok(())
}
