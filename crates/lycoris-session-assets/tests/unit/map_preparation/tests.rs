use super::*;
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
