use super::*;
use crate::{
    background::{BackgroundSlot, BackgroundSlots},
    checkpoint::WorldState,
    world::PlaybackPolicy,
};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

fn resource() -> MapResource {
    MapResource {
        map: 163,
        serial: 9,
        disk: Some(lycoris_core::DiskIndex(369)),
    }
}
fn attach(world: &mut World, resource: MapResource, status: u16) {
    world.map.displayed = Some(resource.map);
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|slot| BackgroundSlot {
        map: if slot == 0 { resource.map as u16 } else { 0 },
        status: if slot == 0 { status } else { 0 },
        flags: 0,
        resource: (slot == 0).then_some(resource),
    }));
}
fn world() -> io::Result<(World, ActorId)> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.actors.create(1, 0, None, 0)?;
    let actor = world.actors.find(1, 0).unwrap();
    attach(&mut world, resource(), 0x40);
    // This synthetic ground fixture has an explicit null RBAD attachment.
    // It must still admit the attached primary phase owner used by Run.
    super::super::background_global::attach_owner(
        &mut world.map.background_globals,
        resource(),
        &super::super::background_global::PreparedRbad::Absent,
    )?;
    Ok((world, actor))
}
fn identity() -> GroundSourceIdentity {
    GroundSourceIdentity {
        resource: resource(),
        archive_digest: [3; 32],
        geometry_digest: Some([7; 32]),
    }
}
fn row(group: u8, accepted: bool, marker: u32) -> BackgroundPayload {
    let mut payload = BackgroundPayload::reset(!accepted);
    payload.words_1430_145f[0] = (u32::from(group) << 24) | 0x21;
    payload.words_1430_145f[1] = marker;
    payload.words_1430_145f[2] = marker.wrapping_add(1);
    payload.words_1430_145f[4] = u32::from(accepted) | 6;
    payload.words_1430_145f[8] = (-0.0f32).to_bits();
    payload.words_1430_145f[10] = 0x41a0_0000;
    payload
}

#[derive(Clone)]
struct Source {
    heights: VecDeque<NativeHeight>,
    edge: bool,
    trace: Arc<Mutex<Vec<String>>>,
    runtime: field_landscape::Runtime,
}
impl Source {
    fn new(rows: &[(f32, BackgroundPayload)]) -> Self {
        let mut runtime = field_landscape::Runtime::new(resource());
        runtime.ground_source = Some(identity());
        runtime.groups.push(field_landscape::Group {
            flags: 0x70,
            origin: [-0.0, 0.0, 0.0],
        });
        Self {
            heights: rows
                .iter()
                .map(|(height, payload)| NativeHeight {
                    height: *height,
                    cache_write: BackgroundWrite::Replace(*payload),
                    source: Some(identity()),
                })
                .collect(),
            edge: false,
            trace: Arc::new(Mutex::new(Vec::new())),
            runtime,
        }
    }
}
impl PreparedGroundSource for Source {
    fn admission(&self) -> GroundAdmission {
        GroundAdmission::Enabled {
            resource: resource(),
            geometry_digest: [7; 32],
        }
    }
    fn identity(&self) -> Option<GroundSourceIdentity> {
        Some(identity())
    }
    fn height(&mut self, point: NativeQuad) -> io::Result<NativeHeight> {
        self.trace
            .lock()
            .unwrap()
            .push(format!("height:{}", point.lane(0)));
        self.runtime.groups[0].origin[1] += 1.0;
        self.heights
            .pop_front()
            .ok_or_else(|| gap("fixture refused height"))
    }
    fn cross_line(
        &mut self,
        group: u8,
        _: NativeQuad,
        _: NativeQuad,
    ) -> io::Result<Option<crate::movement::CrossSegment>> {
        self.trace.lock().unwrap().push(format!("line:{group}"));
        Ok(self.edge.then_some(crate::movement::CrossSegment {
            a: [0.0, 0.0, -1.0],
            b: [0.0, 0.0, 1.0],
            cross: [0.0; 3],
        }))
    }
    fn runtime(&self) -> io::Result<Option<field_landscape::Runtime>> {
        Ok(Some(self.runtime.clone()))
    }
}
struct Assets(Source);
impl EventAssets for Assets {
    fn prepare_native_fall_ground(
        &mut self,
        _: GroundBinding,
        _: Option<&field_landscape::Runtime>,
        _: &GroundFrame,
    ) -> io::Result<Box<dyn PreparedGroundSource>> {
        Ok(Box::new(self.0.clone()))
    }
    fn has_landscape(&mut self, _: u32) -> bool {
        true
    }
    fn native_ground_height(
        &mut self,
        _: Option<u32>,
        _: [f32; 3],
    ) -> io::Result<Option<NativeHeight>> {
        Ok(self.0.heights.pop_front())
    }
    fn prepared_ground_admission(&mut self, _: GroundBinding) -> io::Result<GroundAdmission> {
        Ok(self.0.admission())
    }
}

#[test]
fn rejected_cross_reloads1433_after_final_height_and_commits_all_query_words_in_order()
-> io::Result<()> {
    let (mut world, actor) = world()?;
    world.actors.get_mut(actor).unwrap().floor.group = 99;
    let destination = row(3, false, 0x1122_3344);
    let final_row = row(7, true, 0x5566_7788);
    let source = Source::new(&[(17.0, destination), (-4.0, final_row)]);
    let trace = source.trace.clone();
    let mut assets = Assets(source);
    let mut query = PreparedFallGround::new(&world, &mut assets)?;
    let from = NativeQuad::from_f32([1.0, 3.0, 4.0, -0.0]);
    let to = NativeQuad::from_f32([2.0, 9.0, 8.0, 1.0]);
    let answer = query.cross(0x409, from, to)?;
    assert!(!answer.accepted);
    assert_eq!(
        answer.selector, 7,
        "read after rejected cross, not FloorFollow.group or destination group"
    );
    assert_eq!(answer.out, NativeQuad::from_f32([1.0, -4.0, 4.0, -0.0]));
    assert_eq!(
        *trace.lock().unwrap(),
        ["height:2", "line:9", "line:3", "height:1"]
    );
    assert!(world.background_query.is_pristine());
    assert!(world.map.landscape_runtimes.is_empty());
    query.commit(&mut world, actor)?;
    assert_eq!(world.background_query.payload, Some(final_row));
    assert_eq!(world.background_query.source, Some(identity()));
    assert_eq!(world.map.landscape_runtimes[&9].groups[0].origin[1], 2.0);
    assert_eq!(
        assets.0.runtime.groups[0].origin[1], 0.0,
        "provider-global state is untouched"
    );
    Ok(())
}

#[test]
fn edge_slide_rotates_remainder_along_crossed_line_and_takes_slid_height() -> io::Result<()> {
    let (mut world, actor) = world()?;
    let slid_row = row(5, true, 0x0bad_f00d);
    let mut source = Source::new(&[(17.0, row(3, false, 1)), (-6.0, slid_row)]);
    source.edge = true;
    let trace = source.trace.clone();
    let mut assets = Assets(source);
    let mut query = PreparedFallGround::new(&world, &mut assets)?;
    let from = NativeQuad::from_f32([1.0, 3.0, 4.0, 1.0]);
    let to = NativeQuad::from_f32([2.0, 9.0, 8.0, 1.0]);
    let answer = query.cross(0x409, from, to)?;
    assert!(answer.accepted);
    assert_eq!(answer.selector, 5);
    let [x, y, z, _] = answer.out.to_f32();
    // Line +Z (pi/2) biased by 0.15 toward the motion; remainder |cross-to|.
    let distance = 68.0f32.sqrt();
    let line = std::f32::consts::FRAC_PI_2 + 0.15;
    assert!((x - distance * line.cos()).abs() < 1e-3, "{x}");
    assert!((z - distance * line.sin()).abs() < 1e-3, "{z}");
    assert_eq!(y, -6.0);
    let trace = trace.lock().unwrap().clone();
    assert_eq!(trace[..2], ["height:2", "line:9"]);
    assert_eq!(trace.len(), 3, "slid GetHeight replaces the blocked tail");
    query.commit(&mut world, actor)?;
    assert_eq!(world.background_query.payload, Some(slid_row));
    Ok(())
}

#[test]
fn stale_actor_resource_or_shared_query_refuses_commit_without_partial_publication()
-> io::Result<()> {
    for kind in 0..3 {
        let (mut world, actor) = world()?;
        let mut assets = Assets(Source::new(&[(12.0, row(4, true, 29))]));
        let mut query = PreparedFallGround::new(&world, &mut assets)?;
        query.height(NativeQuad::IDENTITY)?;
        match kind {
            0 => {
                assert!(world.actors.remove(actor));
                world.actors.create(1, 0, None, 0)?;
            }
            1 => attach(
                &mut world,
                MapResource {
                    serial: 10,
                    ..resource()
                },
                0x40,
            ),
            _ => world.background_query.payload = Some(row(21, true, 44)),
        }
        let before = world.seeded_digest("fixture".into());
        assert!(query.commit(&mut world, actor).is_err());
        assert_eq!(world.seeded_digest("fixture".into()), before);
        assert!(world.map.landscape_runtimes.is_empty());
    }
    Ok(())
}

#[test]
fn checkpoint_and_future_digest_keep_complete_query_definition_source_and_group_state()
-> io::Result<()> {
    let (mut world, actor) = world()?;
    let mut assets = Assets(Source::new(&[(12.0, row(4, true, 29))]));
    let mut query = PreparedFallGround::new(&world, &mut assets)?;
    query.height(NativeQuad::IDENTITY)?;
    query.commit(&mut world, actor)?;
    let saved = WorldState::capture(&world);
    let digest = world.seeded_digest("fixture".into());
    let state = world.background_query.clone();
    let terrain_digest = field_landscape::digest(&world.map.landscape_runtimes).unwrap();
    for changed in 0..3 {
        world.background_query = state.clone();
        match changed {
            0 => {
                world
                    .background_query
                    .payload
                    .as_mut()
                    .unwrap()
                    .words_1430_145f[6] = 1
            }
            1 => {
                world
                    .background_query
                    .payload
                    .as_mut()
                    .unwrap()
                    .rejected_14e0 = 1
            }
            _ => {
                world
                    .background_query
                    .source
                    .as_mut()
                    .unwrap()
                    .archive_digest[7] ^= 1
            }
        }
        assert_ne!(world.seeded_digest("fixture".into()), digest);
    }
    world.background_query = state.clone();
    world
        .map
        .landscape_runtimes
        .get_mut(&9)
        .unwrap()
        .ground_source
        .as_mut()
        .unwrap()
        .geometry_digest
        .as_mut()
        .unwrap()[7] ^= 1;
    // Terrain enters the full digest through MapSnapshot.field_landscape_digest,
    // which is already part of the snapshot base supplied to seeded_digest.
    // A constant fixture base deliberately omits that independent owner.
    let changed_terrain = field_landscape::digest(&world.map.landscape_runtimes).unwrap();
    assert_ne!(changed_terrain, terrain_digest);
    let base = |terrain: [u8; 32]| {
        let mut hash = lycoris_core::sha256::Sha256::new();
        hash.update(b"fixture terrain snapshot base");
        hash.update(&terrain);
        hash.finish_hex()
    };
    assert_ne!(
        world.seeded_digest(base(changed_terrain)),
        world.seeded_digest(base(terrain_digest))
    );
    world.map.landscape_runtimes.clear();
    saved.restore(&mut world)?;
    assert_eq!(world.background_query, state);
    assert_eq!(world.seeded_digest("fixture".into()), digest);
    assert_eq!(
        field_landscape::digest(&world.map.landscape_runtimes),
        Some(terrain_digest)
    );
    assert_eq!(
        world.map.landscape_runtimes[&9].groups[0].origin[0].to_bits(),
        (-0.0f32).to_bits()
    );
    Ok(())
}

/// LIBM.A atan2f 11F0B8 and fmodf 11F4F0 have no NaN arms: 2^128 is an
/// ordinary EE word, and atanf's large arm (121068) truncates its sum.
#[test]
fn edge_slide_libm_takes_exponent_255_words() {
    let huge = f32::from_bits(0x7f80_0000);
    assert_eq!(atan2f(huge, 1.0).to_bits(), 0x3fc9_0fda);
    assert_eq!(fmodf(huge, 1.0).to_bits(), 0);
    assert_eq!(fmodf(-huge, 1.0).to_bits(), 0x8000_0000);
}
