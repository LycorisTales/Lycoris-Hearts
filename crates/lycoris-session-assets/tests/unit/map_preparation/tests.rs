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

#[test]
#[ignore = "requires original USA data in LYCORIS_GAME_PATH"]
fn original_usa_494_ambient_quad_and_comparison_maps_use_only_prepared_sources() -> io::Result<()> {
    use lycoris_assets::animation::{self, Sample, Scratch};
    use lycoris_engine::world::background_environment::{BackgroundEnvironment, LightState};
    struct NoReads;
    impl lycoris_formats::source::AssetSource for NoReads {
        fn revision(&self) -> io::Result<lycoris_formats::revision::SourceRevision> {
            panic!("ambient sampling must not scan source")
        }
        fn indices(&self) -> Vec<lycoris_core::DiskIndex> {
            panic!("ambient sampling must not enumerate source")
        }
        fn size(&self, _: lycoris_core::DiskIndex) -> io::Result<u64> {
            panic!("ambient sampling must not query source")
        }
        fn read_range(&self, _: lycoris_core::DiskIndex, _: u64, _: u64) -> io::Result<Vec<u8>> {
            panic!("ambient sampling must not read source")
        }
    }
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH is required"))?;
    let (mut assets, build, _) = SourceAssets::open(std::path::Path::new(&path))?;
    assert_eq!(build, lycoris_core::GameBuild::Usa);
    let mut sources = Vec::new();
    for (map, expected_hash, expected_scene_hash) in [
        (
            494,
            "3e081064713a0851cf8b100cfc5e7cae7199e8c9ade8d40f309d075c83945d48",
            "5a74fa0d302dd0df9c4003577915f29a057a4bcac619421c9f05121fb15621cc",
        ),
        (
            8,
            "246a9c2eefa472f067e7c29ae39a79dc0475435e97da6e899984984c885c2bba",
            "60d9bcdd36f75cedca48b29e2183770ca61c5c090750065f370eccb64e14da1f",
        ),
        (
            754,
            "b1f3b2fdc551af1abacacb46b6b566f7d98a31b11067f52cc2d60f99d897f7eb",
            "3336d86a623baff9947349fec2d811e2d1750368e34fae82e4f2acd173c018d0",
        ),
        (
            990,
            "427f1b97e7afd771af9d7101df330ca0ffeb84e57fe3c4d79508e1d662a513d2",
            "69b335a0feaaac09a7d74a6372ebb10fd619a71c305f271fdead319b6f875f63",
        ),
    ] {
        assets.prepare_map_load(map)?;
        let archive =
            PreparedMapArchive::load_in_session(assets.source.as_ref(), map, 32 * 1024 * 1024)?
                .expect("original USA map archive");
        let scene = archive
            .decode_attachment(3, DECODE_LIMIT)?
            .expect("original USA FSS scene");
        let mut scene_sha = lycoris_core::sha256::Sha256::new();
        scene_sha.update(&scene);
        assert_eq!(scene_sha.finish_hex(), expected_scene_hash);
        let bytes = archive
            .decode_attachment(4, DECODE_LIMIT)?
            .expect("original USA SAF");
        let mut sha = lycoris_core::sha256::Sha256::new();
        sha.update(&bytes);
        assert_eq!(sha.finish_hex(), expected_hash);
        sources.push((map, bytes));
    }
    assets.source = Box::new(NoReads);
    let expected494 = [
        (0.0, [0x3ea6_a6a7, 0x3ece_ced0, 0x3f39_b9ba, 0]),
        (30.0, [0x3ea6_a6a7, 0x3ece_ced0, 0x3f39_b9ba, 0x41f0_0000]),
        (33.5, [0x3f1e_2e2e, 0x3f37_0706, 0x3f45_d5d5, 0x4205_a000]),
        (72.5, [0x3f5c_dcde, 0x3f5c_dcde, 0x3f5b_dbdd, 0x4291_0000]),
        (105.5, [0x3ea6_a6a7, 0x3ece_ced0, 0x3f39_b9ba, 0x4238_0000]),
        (119.0, [0x3ea6_a6a7, 0x3ece_ced0, 0x3f39_b9ba, 0]),
        (120.0, [0x3ea6_a6a4, 0x3ece_cecc, 0x3f39_b9b7, 0x3e02_eb97]),
    ];
    for (frame, expected) in expected494 {
        assert_eq!(
            assets.sample_background_ambient_quad(494, frame)?,
            Some(expected)
        );
    }
    for (map, bytes) in sources {
        let prepared = assets.prepared_background_environment(map)?.unwrap();
        assert!(prepared.ambient_writer);
        // All four original scenes contain this exact opcode9. Its AF1 is
        // independent of the absence of an animated LFlare/LGlare writer.
        let flare = LightState {
            strength_a0: 0x3e99_999a,
            falloff_a4: 0x3f00_0000,
            colour_a8: 0x008c_8c8c,
            bytes_ac_af: [4, 0, 1, 1],
        };
        assert_eq!(prepared.glare_write, None);
        assert_eq!(prepared.flare_write, Some(flare));
        assert!(!prepared.light_writer);
        let parsed =
            lycoris_formats::fas::parse(&bytes, SEGMENT_LIMIT, Default::default())?.unwrap();
        let channel = parsed
            .tracks
            .iter()
            .filter(|t| t.name_bytes() == b"AmbientColor")
            .flat_map(|t| &t.channels)
            .find(|c| c.slot == 0xe0 && c.axis & 0x0f == 0)
            .unwrap();
        let mut scratch = Scratch::new();
        scratch.prepare(&parsed)?;
        let frames: &[f32] = if map == 990 {
            &[0.0, 120.0, 891.0, 2242.0, 5085.0]
        } else {
            &[0.0, 33.5, 35.0, 72.5, 87.5, 105.5, 119.0, 120.0]
        };
        let mut state = BackgroundEnvironment::default();
        let mut expected_lights = state.lights;
        expected_lights.flare = Some(flare);
        state.attach(
            lycoris_engine::world::MapResource {
                map,
                serial: 91,
                disk: None,
            },
            Some(prepared),
            true,
        );
        assert_eq!(state.lights, expected_lights);
        assert!(state.light_qualified);
        assert!(state.lights.enabled());
        for &frame in frames {
            let Sample::Vector(legacy_rgb) =
                animation::sample_channel(channel, frame, &mut scratch)?
            else {
                panic!("native vector ambient")
            };
            let quad = assets.sample_background_ambient_quad(map, frame)?;
            state.run(quad);
            assert_eq!(state.lights, expected_lights);
            if matches!(map, 494 | 8) {
                let quad = quad.expect("qualified cyclic day AmbientColor");
                let colour = state.manager_colour().unwrap();
                assert_eq!(colour[3], 1.0, "key-time W must never become lighting W");
                for lane in 0..3 {
                    assert_eq!(colour[lane].to_bits(), quad[lane]);
                    // Dense source arithmetic receipt observes at most7 ULP
                    // on map8. This bound guards the retained RGB contract.
                    assert!(
                        colour[lane].to_bits().abs_diff(legacy_rgb[lane].to_bits()) <= 8,
                        "map{map} frame{frame} changed authored RGB beyond profile rounding"
                    );
                }
            } else {
                // Clamp/day754 and long +718/title990 keep the same legacy
                // reader; no guessed quad takes ownership or freezes colour.
                assert_eq!(quad, None);
                assert_eq!(state.manager_colour(), None);
                let expected = match (map, frame as u32) {
                    (754, 0 | 119 | 120) => Some([0x3f34_9005, 0x3f27_82f9, 0x3f08_63d9]),
                    (754, 35) => Some([0x3f52_c025, 0x3f50_be23, 0x3f3e_7789]),
                    (990, 0 | 5085) => Some([0x3f5c_dcdf, 0x3f5c_dcdf, 0x3f5c_dcde]),
                    (990, 891) => Some([0x3f6b_ebed; 3]),
                    (990, 2242) => Some([0x3f66_e6e8, 0x3f42_91df, 0x3f5a_dadc]),
                    _ => None,
                };
                if let Some(expected) = expected {
                    assert_eq!(legacy_rgb.map(f32::to_bits), expected);
                }
            }
        }
        if map == 8 {
            let dawn = assets.sample_background_ambient_quad(map, 0.0)?.unwrap();
            let day = assets.sample_background_ambient_quad(map, 35.0)?.unwrap();
            assert_ne!(&dawn[..3], &day[..3], "day SAF must remain animated");
            assert_eq!(day[..3], [0x3f57_d7d9, 0x3f52_d2d4, 0x3f44_c4c6]);
        }
    }
    assert_eq!(assets.sample_background_ambient_quad(494, 121.0)?, None);
    Ok(())
}

#[test]
fn prepared_scene_light_writes_keep_raw_fields_boolean_order_and_last_record() -> io::Result<()> {
    use crate::background_globals::PhaseConsumers;
    use lycoris_engine::world::background_environment::LightState;
    let flare = [
        0x9a, 0x99, 0x99, 0x3e, 0, 0, 0, 0x3f, 0x8c, 0x8c, 0x8c, 0, 4, 0, 0, 1, 1, 0, 0, 0,
    ];
    let mut final_glare = [0xcc; 20];
    final_glare[..4].copy_from_slice(&0x8000_0000u32.to_le_bytes());
    final_glare[4..8].copy_from_slice(&0x7fc0_1234u32.to_le_bytes());
    final_glare[8..12].copy_from_slice(&0x8040_2010u32.to_le_bytes());
    final_glare[12] = 7;
    final_glare[13] = 8;
    final_glare[15] = 0;
    final_glare[16] = 3;
    let mut payload = Vec::new();
    for (opcode, record) in [(8u32, flare), (9, flare), (8, final_glare)] {
        payload.extend_from_slice(&opcode.to_le_bytes());
        payload.extend_from_slice(&record);
    }
    payload.extend_from_slice(&1u32.to_le_bytes());
    let mut scene = b"FSS\0".to_vec();
    for word in [payload.len() as u32, 0, 0] {
        scene.extend_from_slice(&word.to_le_bytes());
    }
    scene.extend(payload);
    let prepared = PhaseConsumers::prepare(Some(&scene), None)?.environment();
    assert_eq!(prepared.seed_rgb, None);
    assert!(!prepared.ambient_writer);
    assert!(!prepared.light_writer);
    assert_eq!(
        prepared.flare_write,
        Some(LightState {
            strength_a0: 0x3e99_999a,
            falloff_a4: 0x3f00_0000,
            colour_a8: 0x008c_8c8c,
            bytes_ac_af: [4, 0, 1, 1],
        })
    );
    assert_eq!(
        prepared.glare_write,
        Some(LightState {
            strength_a0: 0x8000_0000,
            falloff_a4: 0x7fc0_1234,
            colour_a8: 0x8040_2010,
            bytes_ac_af: [7, 8, 1, 0],
        })
    );
    let absent = PhaseConsumers::prepare(None, None)?.environment();
    assert_eq!(absent.glare_write, None);
    assert_eq!(absent.flare_write, None);
    Ok(())
}
