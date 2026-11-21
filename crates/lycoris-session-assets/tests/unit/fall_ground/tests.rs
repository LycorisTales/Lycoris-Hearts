use super::*;
use lycoris_core::GameBuild;
use lycoris_engine::{
    background::{BackgroundSlot, BackgroundSlots, LandscapeVisibilityRequest},
    fall_control::FallQueries,
    world::{
        EventAssets, PlaybackPolicy, World, background_global, fall_ground::PreparedFallGround,
    },
};
use lycoris_formats::source::AssetSource;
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
        object_visibility: Default::default(),
        object_rates: Vec::new(),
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
    let selectable = crate::SelectableGroups::find(&parsed.groups);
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
            selectable,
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

/// The background height query runs on EE words: an exponent-255 group origin
/// is a value past every bound, and an exponent-255 query Y with no normal
/// hit within 250 comes back as the height word over a reset payload.
#[test]
fn exponent_255_words_take_the_ee_answer() -> io::Result<()> {
    let mut assets = assets()?;
    install_geometry(&mut assets, 7)?;
    let cache = assets.landscapes.get_mut(&7).unwrap().as_mut().unwrap();
    // Group 1's origin X is the word 0x7FC00000: 1.5 x 2^128 on the EE.
    Arc::make_mut(&mut cache.bytes)[84..88].copy_from_slice(&0x7fc0_0000u32.to_le_bytes());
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
    assets.source = Box::new(NoReads);
    let mut query = PreparedFallGround::new(&world, &mut assets)?;
    let height = query.height(NativeQuad::from_f32([2.0, 30.0, 2.0, 1.0]))?;
    assert_eq!(height.to_bits(), 0.0f32.to_bits());
    let words = query.query_state().payload.unwrap().words_1430_145f;
    assert_eq!(words[..5], [0x0001_0203, 0xd155_6677, 0x0222_3344, 0, 13]);
    // 2^128 - 28 truncates to FLT_MAX, so the floor 250 below passes 0.
    let high = NativeQuad([
        2.0f32.to_bits(),
        0x7f80_0000,
        2.0f32.to_bits(),
        1.0f32.to_bits(),
    ]);
    assert_eq!(query.height(high)?.to_bits(), 0x7f80_0000);
    query.commit(&mut world, actor)?;
    assert_eq!(
        world.background_query.payload,
        Some(BackgroundPayload::reset(true))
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

fn attach(world: &mut World, resource: MapResource) {
    world.map.displayed = Some(resource.map);
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
        map: if index == 0 { resource.map as u16 } else { 0 },
        status: if index == 0 { 0x40 } else { 0 },
        flags: 0,
        resource: (index == 0).then_some(resource),
    }));
}

/// Without a scene binding a Fall query writes Command 0x48 and Command 0x49
/// only to the first header of a kind (low two bits) and id.
#[test]
fn bindingless_queries_write_only_the_first_header_of_a_kind_and_id() -> io::Result<()> {
    let mut assets = assets()?;
    install_geometry(&mut assets, 7)?;
    let cache = assets.landscapes.get_mut(&7).unwrap().as_mut().unwrap();
    // Group 1 becomes a second kind-0 group 10.
    let bytes = Arc::make_mut(&mut cache.bytes);
    bytes[76..78].copy_from_slice(&0x70u16.to_le_bytes());
    bytes[78] = 10;
    cache.geometry_digest = hash_bytes(&cache.bytes);
    let parsed = rlf::parse(&cache.bytes, LANDSCAPE_GROUPS, LANDSCAPE_TRIANGLES)?;
    cache.states = parsed
        .groups
        .iter()
        .map(landscape::GroupState::from_authored)
        .collect::<io::Result<_>>()?;
    cache.authored = cache.states.clone().into();
    assets.map_ground.get_mut(&7).unwrap().geometry_digest = Some(cache.geometry_digest);
    let mut writes = frame();
    writes.landscape_visibility.push(
        LandscapeVisibilityRequest {
            slot: 0,
            kind: 0,
            id: 10,
            hidden: true,
        },
        8,
    )?;
    let moved = [100.0f32, 0.0, 100.0];
    writes.landscape_visibility.push_position(
        lycoris_engine::background::LandscapePositionRequest {
            slot: 0,
            kind: 0,
            id: 10,
            position_bits: moved.map(f32::to_bits),
        },
        8,
    )?;
    assets.source = Box::new(NoReads);
    let mut source = snapshot(&assets, binding(7), None, &writes)?;
    source.height(NativeQuad::from_f32([2.0, 30.0, 2.0, 1.0]))?;
    let staged = source.runtime()?.unwrap();
    assert_ne!(staged.groups[0].flags & 0x8000, 0);
    assert_eq!(staged.groups[0].origin, moved);
    assert_eq!(staged.groups[1].flags & 0x8000, 0);
    assert_eq!(staged.groups[1].origin, [0.0; 3]);
    Ok(())
}
