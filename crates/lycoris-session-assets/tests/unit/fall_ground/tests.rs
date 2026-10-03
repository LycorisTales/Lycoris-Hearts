use super::*;
use lycoris_core::GameBuild;
use lycoris_engine::{
    background::{BackgroundSlot, BackgroundSlots, LandscapeVisibilityRequest},
    checkpoint::WorldState,
    fall_control::FallQueries,
    world::{
        EventAssets, PlaybackPolicy, World, background_global, fall_ground::PreparedFallGround,
    },
};
use lycoris_formats::{reader::Reader, source::AssetSource};
use std::collections::BTreeMap;

struct MemorySource(BTreeMap<DiskIndex, Vec<u8>>);
impl MemorySource {
    fn empty() -> Self {
        Self(BTreeMap::from([(DiskIndex(5), b"Kods\0\0\0\0".to_vec())]))
    }
}
impl AssetSource for MemorySource {
    fn indices(&self) -> Vec<DiskIndex> {
        self.0.keys().copied().collect()
    }
    fn size(&self, disk: DiskIndex) -> io::Result<u64> {
        self.0
            .get(&disk)
            .map(|bytes| bytes.len() as u64)
            .ok_or(io::ErrorKind::NotFound.into())
    }
    fn read_range(&self, disk: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        let bytes = self.0.get(&disk).ok_or(io::ErrorKind::NotFound)?;
        let start = usize::try_from(offset).map_err(io::Error::other)?;
        let end = start
            .checked_add(usize::try_from(length).map_err(io::Error::other)?)
            .ok_or_else(|| io::Error::other("fixture read overflow"))?;
        bytes
            .get(start..end)
            .map(<[u8]>::to_vec)
            .ok_or(io::ErrorKind::UnexpectedEof.into())
    }
}
struct NoReads;
impl AssetSource for NoReads {
    fn revision(&self) -> io::Result<lycoris_formats::revision::SourceRevision> {
        panic!("ground Run must not rescan revision")
    }
    fn indices(&self) -> Vec<DiskIndex> {
        panic!("ground Run must not enumerate source")
    }
    fn size(&self, _: DiskIndex) -> io::Result<u64> {
        panic!("ground Run must not query source size")
    }
    fn read_range(&self, _: DiskIndex, _: u64, _: u64) -> io::Result<Vec<u8>> {
        panic!("ground Run must not read source")
    }
}
fn resource(map: u32) -> MapResource {
    MapResource {
        map,
        serial: 91,
        disk: Some(DiskIndex(map + 206)),
    }
}
fn binding(map: u32) -> GroundBinding {
    GroundBinding {
        resource: Some(resource(map)),
        status: 0x40,
    }
}
fn frame() -> GroundFrame {
    GroundFrame {
        animation_frame: None,
        day: 0.0,
        objects: Vec::new(),
        visibility: Default::default(),
        landscape_visibility: Default::default(),
    }
}
fn assets() -> io::Result<SourceAssets> {
    SourceAssets::new(Box::new(MemorySource::empty()), GameBuild::Unknown)
}
fn four_kinds() -> Vec<u8> {
    let mut bytes = vec![0; 16 + 4 * 60 + 16 * 16];
    bytes[..4].copy_from_slice(b"RLF2");
    bytes[4] = 4;
    bytes[6..8].copy_from_slice(&16u16.to_le_bytes());
    bytes[8..12].copy_from_slice(&256u32.to_le_bytes());
    for (index, (height, payload)) in [
        (0.0f32, 0xa101_0203u32),
        (12.0, 0xb111_2233),
        (8.0, 0xc122_3344),
        (4.0, 0xd155_6677),
    ]
    .into_iter()
    .enumerate()
    {
        let at = 16 + index * 60;
        bytes[at..at + 2].copy_from_slice(&(0x70u16 | index as u16).to_le_bytes());
        bytes[at + 2] = (10 + index) as u8;
        bytes[at + 4..at + 6].copy_from_slice(&1u16.to_le_bytes());
        for (offset, value) in [(0x18, 0.0f32), (0x20, 0.0), (0x24, 10.0), (0x2c, 10.0)] {
            bytes[at + offset..at + offset + 4].copy_from_slice(&value.to_bits().to_le_bytes());
        }
        for lane in 0..4 {
            bytes[at + 48 + lane * 2..at + 50 + lane * 2]
                .copy_from_slice(&((index * 4 + lane) as u16).to_le_bytes());
        }
        bytes[at + 56..at + 60].copy_from_slice(&payload.to_le_bytes());
        for (lane, vertex) in [
            [0.0, height, 0.0, 1.0],
            [10.0, height, 0.0, 1.0],
            [0.0, height, 10.0, 1.0],
            [-0.0, 1.25, -3.0, 1.0],
        ]
        .into_iter()
        .enumerate()
        {
            for (axis, value) in vertex.into_iter().enumerate() {
                let p = 256 + (index * 4 + lane) * 16 + axis * 4;
                bytes[p..p + 4].copy_from_slice(&value.to_bits().to_le_bytes());
            }
        }
    }
    bytes
}
fn install_geometry(assets: &mut SourceAssets, map: u32) -> io::Result<()> {
    let bytes = four_kinds();
    let parsed = rlf::parse(&bytes, LANDSCAPE_GROUPS, LANDSCAPE_TRIANGLES)?;
    let states: Vec<_> = parsed
        .groups
        .iter()
        .map(landscape::GroupState::from_authored)
        .collect::<io::Result<_>>()?;
    let digest = hash_bytes(&bytes);
    assets.map_ground.insert(
        map,
        PreparedMetadata {
            map,
            disk: DiskIndex(map + 206),
            archive_digest: [3; 32],
            geometry_digest: Some(digest),
        },
    );
    assets.landscapes.insert(
        map,
        Some(LandscapeCache {
            bytes: Arc::new(bytes),
            geometry_digest: digest,
            exit_contacts: 1,
            authored: states.clone().into(),
            states,
            field_binding: None,
            field_prepared: true,
            runtime_owner: None,
        }),
    );
    Ok(())
}
fn payload_of(answer: NativeHeight) -> BackgroundPayload {
    match answer.cache_write {
        BackgroundWrite::Replace(payload) => payload,
        BackgroundWrite::Preserve => panic!("enabled native query must write all words"),
    }
}

#[test]
fn prepared_archive_null_pointer_is_required_to_admit_absence() -> io::Result<()> {
    let mut assets = assets()?;
    assets.landscapes.insert(7, None);
    assert_eq!(
        admission(&assets, binding(7)).unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
    let mut source = MemorySource::empty();
    let mut archive = b"Kods".to_vec();
    archive.extend_from_slice(&10u32.to_le_bytes());
    for _ in 0..10 {
        archive.extend_from_slice(&u32::MAX.to_le_bytes());
    }
    source.0.insert(DiskIndex(213), archive.clone());
    let prepared =
        lycoris_assets::map_archive::PreparedMapArchive::load_in_session(&source, 7, 1024)?
            .unwrap();
    let metadata = PreparedMetadata::prepare(&prepared, None)?;
    assert_eq!(metadata.archive_digest, hash_bytes(&archive));
    assert_eq!(metadata.geometry_digest, None);
    assets.map_ground.insert(7, metadata);
    assets.source = Box::new(NoReads);
    assert_eq!(admission(&assets, binding(7))?, GroundAdmission::Absent);
    let mut source = snapshot(&assets, binding(7), None, &frame())?;
    let answer = source.height(NativeQuad::from_f32([2.0, -9.0, 4.0, -0.0]))?;
    assert_eq!(answer.height.to_bits(), (-9.0f32).to_bits());
    assert_eq!(answer.cache_write, BackgroundWrite::Preserve);
    assert_eq!(source.identity().unwrap().geometry_digest, None);
    let mut wrong = binding(7);
    wrong.resource.as_mut().unwrap().disk = Some(DiskIndex(999));
    assert!(admission(&assets, wrong).is_err());
    assert_eq!(
        admission(
            &assets,
            GroundBinding {
                resource: None,
                status: 0
            }
        )?,
        GroundAdmission::Disabled
    );
    Ok(())
}

#[test]
fn complete_selection_keeps_masked_event_zone_camera_auxiliary_and_rejection_words()
-> io::Result<()> {
    let mut selection = landscape::BackgroundSelection::new(30.0)?;
    for (group, flags, kind, height, raw, aux) in [
        (
            8u8,
            0x70u16,
            0u8,
            0.0f32,
            0xaf01_0203u32,
            Some([-0.0, 1.25, -3.0, 1.0]),
        ),
        (13, 0x31, 1, 12.0, 0xbf11_2233, None),
        (4, 0x72, 2, 8.0, 0xcf22_3344, None),
        (1, 0x73, 3, 4.0, 0xdf55_6677, None),
    ] {
        selection.consider(
            group,
            flags,
            &landscape::GroupHit {
                triangle: 0,
                kind,
                height,
                payload: raw,
                auxiliary_vertex: aux,
            },
        )?;
    }
    assert_eq!(
        payload(&selection),
        BackgroundPayload {
            words_1430_145f: [
                0x0801_0203,
                0xdf55_6677,
                0x0422_3344,
                0,
                15,
                0,
                0,
                0,
                0x8000_0000,
                1.25f32.to_bits(),
                (-3.0f32).to_bits(),
                1.0f32.to_bits()
            ],
            rejected_14e0: 0,
        }
    );
    assert_eq!(
        payload(&landscape::BackgroundSelection::new(30.0)?),
        BackgroundPayload::reset(true)
    );
    Ok(())
}

#[test]
fn prepared_queries_share_geometry_but_keep_groups_private_until_runtime_import() -> io::Result<()>
{
    let mut assets = assets()?;
    install_geometry(&mut assets, 7)?;
    let bytes = assets.landscapes[&7].as_ref().unwrap().bytes.clone();
    let before = Arc::strong_count(&bytes);
    let mut source = snapshot(&assets, binding(7), None, &frame())?;
    assert_eq!(
        Arc::strong_count(&bytes),
        before + 1,
        "snapshot shares the immutable RLF body"
    );
    assets.source = Box::new(NoReads);
    let answer = source.height(NativeQuad::from_f32([2.0, 30.0, 2.0, 1.0]))?;
    assert_eq!(answer.height.to_bits(), 0.0f32.to_bits());
    assert_eq!(
        payload_of(answer).words_1430_145f,
        [
            0x0001_0203,
            0xd155_6677,
            0x0222_3344,
            0,
            15,
            0,
            0,
            0,
            0x8000_0000,
            1.25f32.to_bits(),
            (-3.0f32).to_bits(),
            1.0f32.to_bits()
        ]
    );
    let mut hidden = frame();
    hidden.landscape_visibility.push(
        LandscapeVisibilityRequest {
            slot: 0,
            kind: 0,
            id: 10,
            hidden: true,
        },
        8,
    )?;
    let mut source = snapshot(&assets, binding(7), None, &hidden)?;
    let answer = source.height(NativeQuad::from_f32([2.0, 30.0, 2.0, 1.0]))?;
    assert_eq!(payload_of(answer).rejected_14e0, 1);
    assert_eq!(payload_of(answer).words_1430_145f[4], 14);
    let staged = source.runtime()?.unwrap();
    assert_ne!(staged.groups[0].flags & 0x8000, 0);
    assert_eq!(
        assets.landscapes[&7].as_ref().unwrap().states[0].flags & 0x8000,
        0
    );
    assets.select_field_landscape(resource(7), None)?;
    assets.select_field_landscape(resource(7), Some(&staged))?;
    assert_ne!(
        assets.landscapes[&7].as_ref().unwrap().states[0].flags & 0x8000,
        0,
        "an already selected owner imports the new committed private state"
    );
    Ok(())
}

#[test]
fn mismatched_geometry_or_unprepared_scene_cannot_reuse_a_ready_map_marker() -> io::Result<()> {
    let mut assets = assets()?;
    install_geometry(&mut assets, 7)?;
    assets.source = Box::new(NoReads);
    assets.map_ground.get_mut(&7).unwrap().geometry_digest = Some([9; 32]);
    assert_eq!(
        admission(&assets, binding(7)).unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
    assets.map_ground.get_mut(&7).unwrap().geometry_digest = Some(hash_bytes(&four_kinds()));
    assets
        .landscapes
        .get_mut(&7)
        .unwrap()
        .as_mut()
        .unwrap()
        .field_prepared = false;
    assert!(snapshot(&assets, binding(7), None, &frame()).is_err());
    Ok(())
}

#[test]
fn late_group_precision_refusal_discards_source_shadow_and_full_query_write() -> io::Result<()> {
    let mut assets = assets()?;
    install_geometry(&mut assets, 7)?;
    let cache = assets.landscapes.get_mut(&7).unwrap().as_mut().unwrap();
    Arc::make_mut(&mut cache.bytes)[84..88].copy_from_slice(&f32::NAN.to_bits().to_le_bytes());
    cache.geometry_digest = hash_bytes(&cache.bytes);
    let parsed = rlf::parse(&cache.bytes, LANDSCAPE_GROUPS, LANDSCAPE_TRIANGLES)?;
    cache.states = parsed
        .groups
        .iter()
        .map(landscape::GroupState::from_authored)
        .collect::<io::Result<_>>()?;
    cache.authored = cache.states.clone().into();
    assets.map_ground.get_mut(&7).unwrap().geometry_digest = Some(cache.geometry_digest);
    let mut world = World::new(GameBuild::Unknown, PlaybackPolicy::default());
    attach(&mut world, resource(7));
    background_global::attach_owner(
        &mut world.map.background_globals,
        resource(7),
        &background_global::PreparedRbad::Absent,
    )?;
    world.actors.create(1, 0, None, 0)?;
    let actor = world.actors.find(1, 0).unwrap();
    world.map.landscape_visibility.push(
        LandscapeVisibilityRequest {
            slot: 0,
            kind: 0,
            id: 10,
            hidden: true,
        },
        8,
    )?;
    assets.source = Box::new(NoReads);
    let before = world.seeded_digest("precision fixture".into());
    let mut query = PreparedFallGround::new(&world, &mut assets)?;
    let error = query
        .height(NativeQuad::from_f32([2.0, 30.0, 2.0, 1.0]))
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert!(query.commit(&mut world, actor).is_err());
    assert_eq!(world.seeded_digest("precision fixture".into()), before);
    assert!(world.background_query.is_pristine());
    assert_eq!(
        assets.landscapes[&7].as_ref().unwrap().states[0].flags & 0x8000,
        0
    );
    Ok(())
}

#[test]
fn same_resource_different_body_refuses_current_runtime_import_without_using_old_query_provenance()
-> io::Result<()> {
    let mut assets = assets()?;
    install_geometry(&mut assets, 7)?;
    assets.source = Box::new(NoReads);
    assets.select_field_landscape(resource(7), None)?;
    let mut saved = Runtime::new(resource(7));
    assert!(assets.capture_field_landscape(&mut saved)?);
    assert_eq!(
        saved.ground_source,
        Some(assets.map_ground[&7].identity(resource(7))?)
    );
    let cache = assets.landscapes.get_mut(&7).unwrap().as_mut().unwrap();
    Arc::make_mut(&mut cache.bytes)[72..76].copy_from_slice(&0x0004_0506u32.to_le_bytes());
    cache.geometry_digest = hash_bytes(&cache.bytes);
    assets.map_ground.get_mut(&7).unwrap().geometry_digest = Some(cache.geometry_digest);
    // Same map/disk/serial and group shape; only source content differs.
    let before = assets.landscapes[&7].as_ref().unwrap().states[0];
    assert_eq!(
        assets
            .select_field_landscape(resource(7), Some(&saved))
            .unwrap_err()
            .kind(),
        io::ErrorKind::Unsupported
    );
    assert!(snapshot(&assets, binding(7), Some(&saved), &frame()).is_err());
    let after = assets.landscapes[&7].as_ref().unwrap().states[0];
    assert_eq!(after.flags, before.flags);
    assert_eq!(
        after.origin.map(f32::to_bits),
        before.origin.map(f32::to_bits)
    );
    let mut legacy = saved.clone();
    legacy.ground_source = None;
    assets.select_field_landscape(resource(7), Some(&legacy))?;
    assert!(
        snapshot(&assets, binding(7), Some(&legacy), &frame()).is_err(),
        "ordinary legacy import remains supported; a new Fall requires current source proof"
    );
    assert!(
        snapshot(&assets, binding(7), None, &frame()).is_ok(),
        "a fresh source writer is not refused because of historical query provenance"
    );
    Ok(())
}

fn hash_hex(hash: [u8; 32]) -> String {
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}
fn attach(world: &mut World, resource: MapResource) {
    world.map.displayed = Some(resource.map);
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
        map: if index == 0 { resource.map as u16 } else { 0 },
        status: if index == 0 { 0x40 } else { 0 },
        flags: 0,
        resource: (index == 0).then_some(resource),
    }));
}
fn first_triangle_point(bytes: &[u8]) -> io::Result<NativeQuad> {
    let parsed = rlf::parse(bytes, LANDSCAPE_GROUPS, LANDSCAPE_TRIANGLES)?;
    let group = &parsed.groups[0];
    let state = landscape::GroupState::from_authored(group)?;
    let triangle = Reader::new(&group.triangles[..12]);
    let mut centre = [0.0; 3];
    for lane in 0..3 {
        let index = triangle.u16(lane * 2).map_err(io::Error::other)? as usize;
        let vertex = Reader::new(&parsed.vertices[index * 16..index * 16 + 16]);
        for (axis, value) in centre.iter_mut().enumerate() {
            *value += f32::from_bits(vertex.u32(axis * 4).map_err(io::Error::other)?) / 3.0;
        }
    }
    Ok(NativeQuad::from_f32([
        centre[0] + state.origin[0],
        centre[1] + state.origin[1] + 30.0,
        centre[2] + state.origin[2],
        -0.0,
    ]))
}

fn assert_runtime_future_eq(actual: &Runtime, expected: &Runtime) {
    assert_eq!(actual.resource, expected.resource);
    assert_eq!(actual.ground_source, expected.ground_source);
    assert_eq!(actual.binding, expected.binding);
    assert_eq!(actual.groups.len(), expected.groups.len());
    for (actual, expected) in actual.groups.iter().zip(&expected.groups) {
        assert_eq!(actual.flags, expected.flags);
        assert_eq!(
            actual.origin.map(f32::to_bits),
            expected.origin.map(f32::to_bits)
        );
    }
    assert_eq!(actual.grids.len(), expected.grids.len());
    for (actual, expected) in actual.grids.iter().zip(&expected.grids) {
        assert_eq!(actual.node, expected.node);
        assert_eq!(
            actual.world.map(|row| row.map(f32::to_bits)),
            expected.world.map(|row| row.map(f32::to_bits))
        );
    }
    assert_eq!(actual.locals.len(), expected.locals.len());
    for (actual, expected) in actual.locals.iter().zip(&expected.locals) {
        assert_eq!(
            actual.rotation.map(f32::to_bits),
            expected.rotation.map(f32::to_bits)
        );
        assert_eq!(
            actual.position.map(f32::to_bits),
            expected.position.map(f32::to_bits)
        );
        assert_eq!(
            actual.scale.map(f32::to_bits),
            expected.scale.map(f32::to_bits)
        );
    }
    assert_eq!(
        actual.euler.map(f32::to_bits),
        expected.euler.map(f32::to_bits)
    );
}

#[test]
#[ignore = "requires original USA data in LYCORIS_GAME_PATH"]
fn original_usa_prepared_fall_ground_restores_complete_query_future_without_run_reads()
-> io::Result<()> {
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH is required"))?;
    for (map, archive_hash, geometry_hash, groups) in [
        (
            163,
            "325b183772638d4cdfe102103c19ebe9ee1d30e9e9411df5f827e15dd749f90c",
            "c9cf74b3979033e1138efe0945cc8e6dd1447f35163d752d7d79e58d4866d2e4",
            3usize,
        ),
        (
            754,
            "c4a1b772d038a3077a1c33073e828e6718fe44fff86db6bebf39f71f29a25feb",
            "1811cbc491eb849e78e0094b7870d4af18e9b27b2361f4d5dd47db7559aef63a",
            5,
        ),
    ] {
        let (mut assets, build, _) = SourceAssets::open(std::path::Path::new(&path))?;
        assert_eq!(build, GameBuild::Usa);
        assets.prepare_map_load(map)?;
        let metadata = assets.map_ground[&map];
        assert_eq!(hash_hex(metadata.archive_digest), archive_hash);
        assert_eq!(hash_hex(metadata.geometry_digest.unwrap()), geometry_hash);
        let bytes = assets.landscapes[&map].as_ref().unwrap().bytes.clone();
        assert_eq!(
            rlf::parse(&bytes, LANDSCAPE_GROUPS, LANDSCAPE_TRIANGLES)?
                .groups
                .len(),
            groups
        );
        let point = first_triangle_point(&bytes)?;
        let mut world = World::new(build, PlaybackPolicy::default());
        attach(&mut world, resource(map));
        let rbad = assets.prepared_background_rbad(map)?.unwrap();
        background_global::attach_owner(&mut world.map.background_globals, resource(map), &rbad)?;
        world.actors.create(1, 0, None, 0)?;
        let actor = world.actors.find(1, 0).unwrap();
        assets.source = Box::new(NoReads);
        let mut query = PreparedFallGround::new(&world, &mut assets)?;
        query.height(point)?;
        assert!(
            query.query_state().payload.unwrap().accepted(),
            "actual first normal triangle must be hit"
        );
        assert_eq!(
            query.query_state().source,
            Some(metadata.identity(resource(map))?)
        );
        query.commit(&mut world, actor)?;
        let saved = WorldState::capture(&world);
        let mut warm = PreparedFallGround::new(&world, &mut assets)?;
        let warm_answer = warm.cross(0x400, point, point)?;
        assert!(warm_answer.accepted);
        assert_eq!(warm_answer.out.0[3], point.0[3]);
        warm.commit(&mut world, actor)?;
        let warm_state = world.background_query.clone();
        let warm_digest = world.seeded_digest("actual RLF fixture".into());
        let warm_runtime = world.map.landscape_runtimes[&91].clone();
        let (mut cold_assets, cold_build, _) = SourceAssets::open(std::path::Path::new(&path))?;
        assert_eq!(cold_build, build);
        cold_assets.prepare_map_load(map)?;
        assert_eq!(cold_assets.map_ground[&map], metadata);
        cold_assets.source = Box::new(NoReads);
        let mut cold_world = World::new(build, PlaybackPolicy::default());
        saved.restore(&mut cold_world)?;
        let mut cold = PreparedFallGround::new(&cold_world, &mut cold_assets)?;
        let cold_answer = cold.cross(0x400, point, point)?;
        assert_eq!(cold_answer, warm_answer);
        cold.commit(&mut cold_world, actor)?;
        assert_eq!(cold_world.background_query, warm_state);
        assert_eq!(
            cold_world.seeded_digest("actual RLF fixture".into()),
            warm_digest
        );
        assert_runtime_future_eq(&cold_world.map.landscape_runtimes[&91], &warm_runtime);
        assert_eq!(cold_world.map.landscape_runtimes[&91].groups.len(), groups);
    }
    Ok(())
}
