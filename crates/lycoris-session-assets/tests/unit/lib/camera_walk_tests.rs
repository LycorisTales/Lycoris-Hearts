use super::*;
use lycoris_engine::world::EventAssets;

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source"]
fn dynamic_warp_event_admission_uses_session_identity_without_directory_rescans() -> io::Result<()>
{
    use std::{cell::Cell, rc::Rc};
    struct CountedSource {
        inner: Box<dyn AssetSource>,
        revisions: Rc<Cell<u32>>,
        validations: Rc<Cell<u32>>,
        reads: Rc<Cell<u32>>,
    }
    impl AssetSource for CountedSource {
        fn revision(&self) -> io::Result<lycoris_formats::revision::SourceRevision> {
            self.revisions.set(self.revisions.get() + 1);
            self.inner.revision()
        }
        fn validate_revision(
            &self,
            revision: &lycoris_formats::revision::SourceRevision,
        ) -> io::Result<()> {
            self.validations.set(self.validations.get() + 1);
            self.inner.validate_revision(revision)
        }
        fn indices(&self) -> Vec<DiskIndex> {
            self.inner.indices()
        }
        fn size(&self, index: DiskIndex) -> io::Result<u64> {
            self.inner.size(index)
        }
        fn read_range(&self, index: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
            self.reads.set(self.reads.get() + 1);
            self.inner.read_range(index, offset, length)
        }
    }
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, build, _) = SourceAssets::open(Path::new(&path))?;
    assert_eq!(build, GameBuild::Usa);
    assert!(
        assets.source_revision.is_some(),
        "opening establishes the source identity"
    );
    let revisions = Rc::new(Cell::new(0));
    let validations = Rc::new(Cell::new(0));
    let reads = Rc::new(Cell::new(0));
    assets.source = Box::new(CountedSource {
        inner: assets.source,
        revisions: Rc::clone(&revisions),
        validations: Rc::clone(&validations),
        reads: Rc::clone(&reads),
    });
    assert!(
        assets.event_script(800, 4)?.is_some(),
        "original Journey Pig script"
    );
    assert!(
        assets.landscapes.len() > 10,
        "literal destination discovery remains intact"
    );
    for map in assets.landscapes.keys() {
        assert!(assets.map_scripts.contains_key(map));
        assert!(assets.map_particles.contains_key(map));
        assert!(assets.map_winds.contains_key(map));
    }
    assert_eq!(
        revisions.get(),
        0,
        "runtime admission must not enumerate the source directory"
    );
    assert_eq!(
        validations.get(),
        0,
        "the playback callback retains its session identity"
    );
    assert_eq!(
        assets.admitted_events.iter().copied().collect::<Vec<_>>(),
        [(800, 4)]
    );
    let first_reads = reads.get();
    assert!(first_reads > 0);
    assert!(assets.event_script(800, 4)?.is_some());
    assert_eq!(
        reads.get(),
        first_reads,
        "reopening retains all admitted resources"
    );
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source"]
fn dynamic_event_admission_prepares_map_and_replacement_entry() -> io::Result<()> {
    use lycoris_engine::{
        background::BackgroundLoad,
        commands::request::{EngineRequest, RequestOrigin},
        world::{PlaybackPolicy, World},
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, build, _) = SourceAssets::open(Path::new(&path))?;
    assert_eq!(build, GameBuild::Usa);
    let menu_started = std::time::Instant::now();
    assert!(assets.event_script(802, 1)?.is_some());
    eprintln!(
        "EVENT802 menu_admission_ms={:.3} maps={} models={} admitted={:?}",
        menu_started.elapsed().as_secs_f64() * 1000.0,
        assets.landscapes.len(),
        assets.models.len(),
        assets.admitted_events
    );

    assert_eq!(
        assets.landscapes.keys().copied().collect::<Vec<_>>(),
        vec![165]
    );
    assert!(
        assets.models.is_empty(),
        "menu only names abstract character9900"
    );
    assert_eq!(
        assets.admitted_events.iter().copied().collect::<Vec<_>>(),
        vec![(802, 1)]
    );
    let selected_started = std::time::Instant::now();
    assert!(assets.event_script(802, 12)?.is_some());
    eprintln!(
        "EVENT802 script12_admission_ms={:.3} maps={} models={} admitted={:?}",
        selected_started.elapsed().as_secs_f64() * 1000.0,
        assets.landscapes.len(),
        assets.models.len(),
        assets.admitted_events
    );
    assert_eq!(assets.landscapes.len(), 1);
    assert!(assets.models.is_empty());
    assert!(!assets.admitted_events.contains(&(516, 1)));
    assert_eq!(
        assets.map_wind_pack(754).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );

    let admission_started = std::time::Instant::now();
    assert!(assets.event_script(516, 1)?.is_some());
    eprintln!(
        "EVENT516 first_admission_ms={:.3}",
        admission_started.elapsed().as_secs_f64() * 1000.0
    );
    assert!(assets.admitted_events.contains(&(516, 1)));
    let _ = assets.map_wind_pack(754)?;
    let _ = assets.sample_map_fog_colour(754, 0)?;
    assert!(assets.scene_cameras.contains_key(&754));
    let prepared_maps = assets.landscapes.len();
    let prepared_models = assets.models.len();
    let repeat_started = std::time::Instant::now();
    assert!(assets.event_script(516, 1)?.is_some());
    eprintln!(
        "EVENT516 cached_admission_ms={:.3}",
        repeat_started.elapsed().as_secs_f64() * 1000.0
    );
    assert_eq!(assets.landscapes.len(), prepared_maps);
    assert_eq!(assets.models.len(), prepared_models);

    // A real static RailCam uses a target-facing camera rotation that
    // generic object-matrix evaluation cannot normalize. Native Create
    // still retains its local position; a missing matrix is not origin.
    let rails = assets
        .camera_rail_table(Some(533))?
        .ok_or_else(|| io::Error::other("map533 rail table missing"))?;
    let rail = &rails.cameras[0];
    assert!(!rail.camera_animated);
    for (actual, expected) in
        rail.camera_rest
            .into_iter()
            .zip([-255.68298_f32, -453.67203, -1408.951])
    {
        assert!(
            (actual - expected).abs() < 0.001,
            "native static rail camera lost authored translation"
        );
    }
    eprintln!(
        "MAP533 native_rest_camera={:?} target={:?}",
        rail.camera_rest, rail.target_rest
    );

    let mut world = World::new(build, PlaybackPolicy::default());
    let origin = RequestOrigin {
        tick: 1,
        slot: 0,
        mode: 1,
        script: 1,
    };
    for map in [994, 754] {
        world.execute(
            &mut assets,
            EngineRequest::BackgroundLoad {
                origin,
                request: BackgroundLoad {
                    slot: 0,
                    map,
                    option: false,
                },
            },
        )?;
        assert_eq!(world.map.displayed, Some(map));
        assert!(world.map.animation.settled);
        assert_eq!(world.map.animation.frame, 0.0);
        world.map.animation.frame = 500.0;
    }

    world.execute(
        &mut assets,
        EngineRequest::BackgroundLoad {
            origin,
            request: BackgroundLoad {
                slot: 0,
                map: 754,
                option: false,
            },
        },
    )?;
    assert_eq!(world.map.animation.frame, 500.0);

    use lycoris_engine::session::{
        EventEntry, LAYOUT_VERSION, PlaybackSession, PreparedEvent, PreparedIdentity,
        SessionOptions,
    };
    let words = [0x0144_5645u32, 0, 0, 0x0001_0140, 533, 0x007f_0044, 0];
    let payload: Vec<u8> = words.into_iter().flat_map(u32::to_le_bytes).collect();
    let prepared = PreparedEvent {
        identity: PreparedIdentity {
            source_revision: assets.source_revision.clone().unwrap_or_default(),
            build,
            semantic_version: "test",
            layout_version: LAYOUT_VERSION,
        },
        entry: EventEntry {
            file: 0,
            script: 1,
            mode: 1,
            schedule_percent: 0.0,
        },
        payload: payload.into(),
        dependencies: Default::default(),
        discovery: Default::default(),
        diagnostics: Vec::new(),
    };
    let options = SessionOptions::new(
        lycoris_engine::flags::EventFlags::from_words([0; 256]),
        lycoris_engine::rng::EngineRandom::from_seed(1),
    );
    let mut session = PlaybackSession::start(prepared, Box::new(assets), options)?;
    let mut previous = None;
    for _ in 0..300 {
        let outcome = session.run_once()?.0;
        let state = session
            .world()
            .map
            .transition
            .map(|transition| transition.state);
        if state != previous {
            eprintln!(
                "MAP533 tick={} displayed={:?} change={state:?} slots={:?}",
                outcome.tick.0,
                session.world().map.displayed,
                session
                    .world()
                    .map
                    .slots
                    .slots()
                    .iter()
                    .map(|slot| (slot.map, slot.status))
                    .collect::<Vec<_>>()
            );
            previous = state;
        }
    }
    eprintln!(
        "MAP533 final displayed={:?} change={:?} fade={:?}",
        session.world().map.displayed,
        session.world().map.transition,
        session.world().fade.get(0).map(|fade| fade.working())
    );
    assert_eq!(session.world().map.displayed, Some(533));
    assert!(
        session.world().map.transition.is_none(),
        "533 initialization still holds"
    );
    assert!(session.world().map.animation.settled);
    assert_eq!(
        session.world().fade.get(0).map_or(0, |fade| fade.working()),
        0,
        "map533 authored initialization did not release black"
    );
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source"]
fn native_title_camera_resolves_authored_camera_and_target() -> io::Result<()> {
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, build, _) = SourceAssets::open(std::path::Path::new(&path))?;
    assert_eq!(build, GameBuild::Usa);
    assets.prepare_map_for_script(990, || false)?;
    let camera = assets
        .camera_scene_object(Some(990), 1, 2, false, 0.0)?
        .ok_or_else(|| io::Error::other("native title RailCam02 missing"))?;
    let target = assets
        .camera_scene_object(Some(990), 1, 2, true, 0.0)?
        .ok_or_else(|| io::Error::other("native title RailCam02Target missing"))?;
    assert!(camera.into_iter().chain(target).all(f32::is_finite));
    assert_ne!(
        camera, target,
        "authored camera and target must define a view direction"
    );
    // The six supplied USA title states keep these exact local/world
    // translations while the background counter progresses 417..3277.
    for (actual, expected) in camera
        .into_iter()
        .zip([-4992.2207, -1009.50964, 123.25891])
        .chain(target.into_iter().zip([-5799.4844, -1009.50964, 123.25891]))
    {
        assert!(
            (actual - expected).abs() < 0.001,
            "native title camera differs from supplied console states: {actual} vs {expected}"
        );
    }
    assert!(assets.camera_scene_lens(Some(990), 1, 2)?.is_some());
    assert_eq!(
        assets.camera_scene_object(Some(990), 1, 99, false, 0.0)?,
        None,
        "an absent named camera must not invent a pose"
    );
    eprintln!("native title authored RailCam02 camera={camera:?} target={target:?}");
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source"]
fn usa_shared_model_resources_use_real_metadata_and_source_completion() -> io::Result<()> {
    use lycoris_engine::model_development::DevelopmentResult;
    use lycoris_engine::model_resources::{Key, ModelResources, SourceLocator};
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, build, _) = SourceAssets::open(std::path::Path::new(&path))?;
    assert_eq!(build, GameBuild::Usa);
    assets.prepare_script_resource_metadata()?;
    let packing = lycoris_engine::world::packing_files::PackingFiles::default();
    let key = Key {
        character: 3099,
        selector: 1,
    };
    let animation = Key {
        character: 3099,
        selector: 0x1801,
    };
    let mut pool = ModelResources::default();
    {
        let mut locator = SourceLocator {
            assets: &mut assets,
            packing: &packing,
        };
        assert_eq!(pool.load_model(key, 0, 1, &mut locator)?, 0);
        assert_eq!(pool.load_model(key, 0, 1, &mut locator)?, 0);
        assert_eq!(
            pool.develop(key, false, &mut locator)?,
            DevelopmentResult::SourceUnavailable
        );
    }
    let file = pool.model(key).unwrap().file.clone();
    assert_eq!(file.source.disk, 2038);
    let bytes = assets
        .prepare_character_file(file.source)?
        .ok_or_else(|| io::Error::other("source read unavailable"))?;
    assert!(pool.complete_model(key, file.incarnation, bytes)?);
    let mut calls = 0;
    let mut saved = None;
    {
        let mut locator = SourceLocator {
            assets: &mut assets,
            packing: &packing,
        };
        loop {
            let result = pool.develop(key, false, &mut locator)?;
            calls += 1;
            if pool
                .model(key)
                .unwrap()
                .development
                .as_ref()
                .is_some_and(|d| d.phase == 5)
                && saved.is_none()
            {
                saved = Some(pool.clone());
            }
            if result == DevelopmentResult::Complete {
                break;
            }
            assert!(calls < 30);
        }
        let mut restored = saved.unwrap();
        restored.develop(key, true, &mut locator)?;
        assert_eq!(restored, pool);
    }
    let expected = assets
        .selected_model_chain_for_probe(DiskIndex(2038), Some(1))?
        .ok_or_else(|| io::Error::other("selected source model absent"))?;
    assert_eq!(
        pool.get_model(key).unwrap().file.data.as_deref(),
        Some(expected.as_ref())
    );
    assert_eq!(pool.animation(animation).unwrap().references, 2);
    assert_eq!(
        pool.animation(animation)
            .unwrap()
            .file
            .data
            .as_ref()
            .unwrap()
            .len(),
        464
    );
    pool.release_model(key, 1);
    pool.release_animation(animation, 1);
    assert_eq!(pool.model(key).unwrap().references, 1);
    pool.release_model(key, 1);
    pool.release_animation(animation, 1);
    assert!(pool.models().is_empty() && pool.animations().is_empty());
    eprintln!(
        "USA shared resource source span={:?}, development_calls={calls}, model_bytes={}",
        file.source,
        expected.len()
    );
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source"]
fn usa_shared_model_world_io_and_development_boundary() -> io::Result<()> {
    use lycoris_engine::{
        checkpoint::WorldState,
        model_resources::{Key, SourceLocator},
        world::{PlaybackPolicy, World},
    };
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, build, _) = SourceAssets::open(std::path::Path::new(&path))?;
    assets.prepare_script_resource_metadata()?;
    let mut world = World::new(build, PlaybackPolicy::default());
    let key = Key {
        character: 3099,
        selector: 1,
    };
    let mut locator = SourceLocator {
        assets: &mut assets,
        packing: &world.packing_files,
    };
    assert_eq!(
        world.model_resources.load_model(key, 0, 2, &mut locator)?,
        0
    );
    world.prepare_pending_shared_model_reads(&mut assets)?;
    assert_eq!(world.model_resources.model(key).unwrap().file.status, 4);
    assert!(world.model_resources.get_model(key).is_err());
    world.run_shared_model_resources(&mut assets)?;
    assert!(world.model_resources.get_model(key).is_err());
    let checkpoint = WorldState::capture(&world);
    world.model_resources.set_fast(true);
    world.run_shared_model_resources(&mut assets)?;
    let expected = world
        .model_resources
        .get_model(key)
        .unwrap()
        .file
        .data
        .clone();
    assert_eq!(expected.as_ref().unwrap().len(), 93632);
    checkpoint.restore(&mut world)?;
    assert!(!world.model_resources.fast());
    for _ in 0..20 {
        world.run_shared_model_resources(&mut assets)?;
    }
    assert_eq!(
        world.model_resources.get_model(key).unwrap().file.data,
        expected
    );
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source"]
fn model_load_receipt_reads_selected_model_chain() -> io::Result<()> {
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, build, _) = SourceAssets::open(std::path::Path::new(&path))?;
    assert_eq!(build, GameBuild::Usa);
    assert_eq!(assets.model_reads_idle(), Some(true));
    assert_eq!(assets.model_read_complete(DiskIndex(1207), 3)?, Some(true));
    assert!(
        assets
            .selected_model_chain_for_probe(DiskIndex(1207), Some(3))?
            .is_some()
    );
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_GAME_PATH USA source"]
fn packet15_models_expose_the_console_walks() -> io::Result<()> {
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, _, _) = SourceAssets::open(std::path::Path::new(&path))?;
    let jack = assets
        .camera_walk_for(DiskIndex(1207), Some(3))?
        .ok_or_else(|| io::Error::other("Jack walk absent"))?;
    let clive = assets
        .camera_walk_for(DiskIndex(1274), Some(1))?
        .ok_or_else(|| io::Error::other("Clive walk absent"))?;
    assert!((jack.height - 168.91716).abs() < 1.0e-5);
    assert_eq!(jack.radius, 25.0);
    assert!((clive.height - 179.20837).abs() < 1.0e-5);
    assert_eq!(clive.radius, 22.5);
    Ok(())
}
