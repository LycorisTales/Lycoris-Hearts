use super::*;
use crate::{
    actors::{CloneOutcome, CreateOutcome},
    background::{BackgroundSlot, BackgroundSlots},
    character_display::CharacterWalk,
    checkpoint::WorldState,
    fall_control::NativeQuad,
    flags::EventFlags,
    interpreter::Interpreter,
    rng::EngineRandom,
    world::fall_ground::{
        GroundAdmission, GroundBinding, GroundFrame, GroundSourceIdentity, NativeHeight,
        PreparedGroundSource,
    },
};
use std::{cell::Cell, rc::Rc};

fn resource() -> MapResource {
    MapResource {
        map: 163,
        serial: 19,
        disk: Some(DiskIndex(369)),
    }
}
fn identity() -> GroundSourceIdentity {
    GroundSourceIdentity {
        resource: resource(),
        archive_digest: [3; 32],
        geometry_digest: Some([7; 32]),
    }
}

struct WaterSource {
    height: Option<f32>,
    queries: Rc<Cell<usize>>,
}
impl PreparedGroundSource for WaterSource {
    fn admission(&self) -> GroundAdmission {
        GroundAdmission::Enabled {
            resource: resource(),
            geometry_digest: [7; 32],
        }
    }
    fn identity(&self) -> Option<GroundSourceIdentity> {
        Some(identity())
    }
    fn height(&mut self, _: NativeQuad) -> io::Result<NativeHeight> {
        Err(io::Error::other(
            "water hierarchy must not query landscape height",
        ))
    }
    fn cross_line(
        &mut self,
        _: u8,
        _: NativeQuad,
        _: NativeQuad,
    ) -> io::Result<Option<crate::movement::CrossSegment>> {
        Err(io::Error::other(
            "water hierarchy must not query landscape edges",
        ))
    }
    fn runtime(&self) -> io::Result<Option<super::super::field_landscape::Runtime>> {
        Ok(None)
    }
    fn water_surface_height(&mut self, group: u8) -> io::Result<Option<f32>> {
        assert_eq!(group, 2);
        self.queries.set(self.queries.get() + 1);
        Ok(self.height)
    }
}

/// A real selected model/animation preparation with a tiny fixture hierarchy.
/// Only the host preparation method may read either immutable source block.
struct Assets {
    model: Arc<[u8]>,
    animation: Arc<[u8]>,
    tree: Arc<crate::particles::tree::Hierarchy>,
    reads: usize,
    height: Option<f32>,
    queries: Rc<Cell<usize>>,
}
impl Assets {
    fn new() -> Self {
        let stored = |bytes: &[u8]| {
            let mut block = b"SLZ\0".to_vec();
            block.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            block.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            block.extend_from_slice(&0u32.to_le_bytes());
            block.extend_from_slice(bytes);
            block
        };
        let attributes = stored(b"fixture attributes");
        let mut model = b"Kods".to_vec();
        model.extend_from_slice(&2u32.to_le_bytes());
        model.extend_from_slice(&0u32.to_le_bytes());
        model.extend_from_slice(&(attributes.len() as u32).to_le_bytes());
        model.extend_from_slice(&attributes);
        model.extend_from_slice(&stored(b"fixture model"));
        // GroundEffect295574 requests motion1 from selector2. Its native
        // IsAnimOn check reads even Kods member2 before queueing; an empty
        // archive models an absent motion and cannot support this fixture.
        let mut animation = b"Kods".to_vec();
        animation.extend_from_slice(&4u32.to_le_bytes());
        for offset in [u32::MAX, u32::MAX, 0, u32::MAX] {
            animation.extend_from_slice(&offset.to_le_bytes());
        }
        // A complete, empty-controller FAS/HFAS package keeps the retained
        // member valid if this fixture later admits animation sampling.
        animation.extend_from_slice(b"FAS\0");
        for word in [0u32, 0, 16] {
            animation.extend_from_slice(&word.to_le_bytes());
        }
        animation.extend_from_slice(b"HFAS");
        for word in [32u32, 16, 0] {
            animation.extend_from_slice(&word.to_le_bytes());
        }
        let mut header = [0u8; 32];
        header[8..12].copy_from_slice(&lycoris_formats::fas::HFAS_VERSION.to_le_bytes());
        header[12..16].copy_from_slice(&40.0f32.to_le_bytes());
        animation.extend_from_slice(&header);
        Self {
            model: model.into(),
            animation: animation.into(),
            tree: Arc::new((
                vec![[0; 16]],
                vec![crate::dynamics::NodeChannels {
                    position: [0.0; 3],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: [1.0; 3],
                    pivot: crate::dynamics::IDENTITY,
                    runtime_root: false,
                }],
                vec![None],
                vec![0],
            )),
            reads: 0,
            height: Some(30.0),
            queries: Rc::new(Cell::new(0)),
        }
    }
}
impl EventAssets for Assets {
    fn character_file_source_owned(&self) -> bool {
        true
    }
    fn character_file_span(
        &mut self,
        character: u16,
        kind: u8,
        list: u16,
    ) -> io::Result<Option<crate::character_files::SourceSpan>> {
        let bytes = match (character, kind, list) {
            (4014, 0, 2) => &self.model,
            (4014, 5, 2) => &self.animation,
            _ => return Ok(None),
        };
        Ok(Some(crate::character_files::SourceSpan {
            disk: u32::from(character),
            offset: u64::from(kind),
            length: bytes.len() as u64,
        }))
    }
    fn prepare_character_file(
        &mut self,
        span: crate::character_files::SourceSpan,
    ) -> io::Result<Option<Arc<[u8]>>> {
        self.reads += 1;
        Ok(Some(if span.offset == 0 {
            self.model.clone()
        } else {
            self.animation.clone()
        }))
    }
    fn actor_node_tree(
        &mut self,
        _: DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<crate::particles::tree::Hierarchy>>> {
        Ok(Some(self.tree.clone()))
    }
    fn prepare_native_fall_ground(
        &mut self,
        binding: GroundBinding,
        _: Option<&super::super::field_landscape::Runtime>,
        _: &GroundFrame,
    ) -> io::Result<Box<dyn PreparedGroundSource>> {
        assert_eq!(binding.resource, Some(resource()));
        Ok(Box::new(WaterSource {
            height: self.height,
            queries: self.queries.clone(),
        }))
    }
}

fn walk() -> CharacterWalk {
    CharacterWalk {
        height: 90.0,
        radius: 15.0,
        half_x: 25.0,
        half_z: 50.0,
        kind: 0,
        centre_x: 3.0,
        centre_z: -7.0,
    }
}
fn fixture() -> io::Result<(World, Assets, Interpreter, ActorId, ActorId)> {
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.field_active = true;
    world.map.displayed = Some(resource().map);
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|slot| BackgroundSlot {
        map: if slot == 0 { resource().map as u16 } else { 0 },
        status: if slot == 0 { 0x40 } else { 0 },
        flags: 0,
        resource: (slot == 0).then_some(resource()),
    }));
    // This synthetic selected map has an explicit null RBAD attachment;
    // PreparedFallGround still consumes the actual primary phase owner.
    super::super::background_global::attach_owner(
        &mut world.map.background_globals,
        resource(),
        &super::super::background_global::PreparedRbad::Absent,
    )?;
    let CreateOutcome::Created(owner) = world.actors.create(1000, 4, None, 0)? else {
        return Err(io::Error::other("ground owner fixture absent"));
    };
    let actor = world.actors.get_mut(owner).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.collision_present = true;
    actor.attributes = Some(crate::actors::AttributeFacts {
        ground_effect: true,
        ..Default::default()
    });
    actor.camera_walk = Some(walk());
    actor.run_priority = 10;
    actor.floor.land_normal = 14;
    actor.floor.group = 2;
    actor.set_local_position(Vector3::new(10.0, 40.0, 20.0));
    actor.set_local_posture(placement::Posture {
        pitch: 0.3,
        yaw: 0.7,
        roll: -0.2,
    });
    actor.run_display_matrix();
    let mut assets = Assets::new();
    world.tail_model_attached(&mut assets, owner)?;
    world.initialize_ground_water_resources(&mut assets)?;
    world.prepare_pending_shared_model_reads(&mut assets)?;
    world.model_resources.set_fast(true);
    world.run_shared_model_resources(&mut assets)?;
    let CreateOutcome::Created(smoke) = world.actors.create(4014, 0, None, 0)? else {
        return Err(io::Error::other("shared smoke fixture absent"));
    };
    let interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(91),
    );
    Ok((world, assets, interpreter, owner, smoke))
}
fn effect(world: &World, owner: ActorId) -> ActorId {
    let instance = world
        .actors
        .get(owner)
        .unwrap()
        .ground_water
        .unwrap()
        .instance
        .unwrap();
    world.actors.find(4014, u32::from(instance)).unwrap()
}

#[test]
fn ground_constructor_scale_uses_walk_shape_once_and_clones_have_no_ground_class() -> io::Result<()>
{
    assert_eq!(GroundWaterEffectState::new(None).scale, [1.0; 4]);
    let mut source = walk();
    source.kind = 1;
    assert_eq!(
        GroundWaterEffectState::new(Some(source)).scale,
        [15.0 * f32::from_bits(0x3D23_D70A); 4]
    );
    source.kind = 0;
    assert_eq!(
        GroundWaterEffectState::new(Some(source)).scale,
        [1.0, 1.5, 2.0, 1.5]
    );
    let (mut world, mut assets, _, owner, _) = fixture()?;
    let original = world.actors.get(owner).unwrap().ground_water;
    world
        .actors
        .get_mut(owner)
        .unwrap()
        .camera_walk
        .as_mut()
        .unwrap()
        .half_x = 500.0;
    world.tail_model_attached(&mut assets, owner)?;
    assert_eq!(world.actors.get(owner).unwrap().ground_water, original);
    let CloneOutcome::Created(clone) = world.actors.create_clone(owner, 0, 7, 0)? else {
        return Err(io::Error::other("clone fixture absent"));
    };
    assert_eq!(world.actors.get(clone).unwrap().ground_water, None);
    assert!(!world.actors.get(clone).unwrap().ground_effect_enabled);
    Ok(())
}

#[test]
fn persistent_water_uses_unique_prepared_model_and_updates_only_connect_y_and_yaw() -> io::Result<()>
{
    let (mut world, mut assets, mut interpreter, owner, smoke) = fixture()?;
    let reads = assets.reads;
    let random = interpreter.random.clone();
    world.ground_water_effects_stage(&mut assets, Some(&mut interpreter))?;
    let ripple = effect(&world, owner);
    assert_ne!(ripple, smoke);
    let actor = world.actors.get(ripple).unwrap();
    assert_eq!(actor.modelling_selector, Some(2));
    assert_eq!(actor.animation_slot(3), Some(0x1402));
    let request = actor.anim.next_parked().or(actor.anim.running()).unwrap();
    assert_eq!(
        (
            request.slot,
            request.index,
            request.behaviour,
            request.repeats
        ),
        (3, 1, 1, -1)
    );
    assert_eq!(actor.run_priority, 11);
    assert_eq!(
        actor.movement.connection().params.offset,
        [3.0, -11.0, -7.0, 1.0]
    );
    assert_eq!(
        actor.rotate.current,
        placement::Posture {
            pitch: 0.0,
            yaw: 0.7,
            roll: 0.0
        }
    );
    assert_eq!(assets.reads, reads);
    assert_eq!(interpreter.random, random);
    assert!(world.actors.get(smoke).is_some());
    let params = &mut world
        .actors
        .get_mut(ripple)
        .unwrap()
        .movement
        .connection_mut()
        .params;
    params.offset = [17.0, 5.0, -21.0, 2.0];
    params.angle_x = 0.4;
    params.angle_y = 0.8;
    params.field_152 = 7;
    let actor = world.actors.get_mut(owner).unwrap();
    actor.set_local_position(Vector3::new(40.0, 44.0, 60.0));
    actor.set_local_posture(placement::Posture {
        pitch: 0.9,
        yaw: -0.6,
        roll: 0.1,
    });
    actor.camera_walk.as_mut().unwrap().centre_x = 99.0;
    // GroundEffect calls MakeMatrix before display: retain the stale display
    // cache to ensure the new water offset uses the current root height44.
    assert_eq!(actor.display_world.unwrap().position.y, 40.0);
    assets.height = Some(28.0);
    world.ground_water_effects_stage(&mut assets, Some(&mut interpreter))?;
    assert_eq!(effect(&world, owner), ripple);
    let actor = world.actors.get(ripple).unwrap();
    assert_eq!(
        actor.movement.connection().params.offset,
        [17.0, -17.0, -21.0, 1.0]
    );
    assert_eq!(actor.movement.connection().params.angle_x, 0.4);
    assert_eq!(actor.movement.connection().params.angle_y, 0.8);
    assert_eq!(actor.movement.connection().params.field_152, 7);
    assert_eq!(actor.run_priority, 11);
    assert_eq!(actor.rotate.current.yaw, -0.6);
    assert_eq!(assets.reads, reads);
    Ok(())
}

#[test]
fn disabled_water_deletes_before_background_collision_and_warmup_gates() -> io::Result<()> {
    let (mut world, mut assets, mut interpreter, owner, smoke) = fixture()?;
    world.ground_water_effects_stage(&mut assets, Some(&mut interpreter))?;
    let ripple = effect(&world, owner);
    let queries = assets.queries.get();
    world.map.slots = BackgroundSlots::from_slots(std::array::from_fn(|_| BackgroundSlot {
        map: 0,
        status: 0x2000,
        flags: 0,
        resource: None,
    }));
    let actor = world.actors.get_mut(owner).unwrap();
    actor.ground_effect_enabled = false;
    actor.ground_effect_warmup = 3;
    actor.collision_present = false;
    actor.ground_airborne_mask = 5;
    world.ground_water_effects_stage(&mut assets, Some(&mut interpreter))?;
    let actor = world.actors.get(owner).unwrap();
    assert_eq!(actor.ground_water.unwrap().instance, None);
    assert_eq!(actor.ground_effect_warmup, 3);
    assert_eq!(actor.ground_airborne_mask, 5);
    assert_eq!(assets.queries.get(), queries);
    assert!(world.actors.get(ripple).is_none());
    assert!(world.actors.get(smoke).is_some());
    Ok(())
}

#[test]
fn missing_collision_holds_ground_warmup_and_warmup_consumes_one_native_run() -> io::Result<()> {
    let (mut world, mut assets, mut interpreter, owner, _) = fixture()?;
    let actor = world.actors.get_mut(owner).unwrap();
    actor.ground_effect_warmup = 3;
    actor.collision_present = false;
    world.ground_water_effects_stage(&mut assets, Some(&mut interpreter))?;
    world.ground_effect_audio_stage(&mut assets)?;
    assert_eq!(world.actors.get(owner).unwrap().ground_effect_warmup, 3);
    assert_eq!(assets.queries.get(), 0);
    world.actors.get_mut(owner).unwrap().collision_present = true;
    for remaining in [2, 1, 0] {
        world.ground_water_effects_stage(&mut assets, Some(&mut interpreter))?;
        world.ground_effect_audio_stage(&mut assets)?;
        assert_eq!(
            world.actors.get(owner).unwrap().ground_effect_warmup,
            remaining
        );
        assert_eq!(
            world
                .actors
                .get(owner)
                .unwrap()
                .ground_water
                .unwrap()
                .instance,
            None
        );
        assert_eq!(assets.queries.get(), 0);
    }
    world.ground_water_effects_stage(&mut assets, Some(&mut interpreter))?;
    assert!(
        world
            .actors
            .get(owner)
            .unwrap()
            .ground_water
            .unwrap()
            .instance
            .is_some()
    );
    Ok(())
}

#[test]
fn water_requires_strict_root_height_and_missing_instance_stays_latched() -> io::Result<()> {
    let (mut world, mut assets, mut interpreter, owner, _) = fixture()?;
    world.ground_water_effects_stage(&mut assets, Some(&mut interpreter))?;
    let ripple = effect(&world, owner);
    let instance = world
        .actors
        .get(owner)
        .unwrap()
        .ground_water
        .unwrap()
        .instance;
    world.remove_actor_with_scripts(&mut assets, Some(&mut interpreter), ripple)?;
    world.ground_water_effects_stage(&mut assets, Some(&mut interpreter))?;
    assert_eq!(
        world
            .actors
            .get(owner)
            .unwrap()
            .ground_water
            .unwrap()
            .instance,
        instance
    );
    assert!(
        world
            .actors
            .find(4014, u32::from(instance.unwrap()))
            .is_none()
    );
    assets.height = Some(40.0);
    world.ground_water_effects_stage(&mut assets, Some(&mut interpreter))?;
    assert_eq!(
        world
            .actors
            .get(owner)
            .unwrap()
            .ground_water
            .unwrap()
            .instance,
        None
    );
    assets.height = Some(30.0);
    world.ground_water_effects_stage(&mut assets, Some(&mut interpreter))?;
    let replacement = effect(&world, owner);
    assert_ne!(replacement, ripple);
    world.actors.get_mut(owner).unwrap().floor.land_normal = 13;
    let queries = assets.queries.get();
    world.ground_water_effects_stage(&mut assets, Some(&mut interpreter))?;
    assert_eq!(assets.queries.get(), queries);
    assert!(world.actors.get(replacement).is_none());
    Ok(())
}

#[test]
fn ground_water_model_detach_deletes_only_its_instance_and_checkpoint_restores_it() -> io::Result<()>
{
    let (mut world, mut assets, mut interpreter, owner, smoke) = fixture()?;
    world.ground_water_effects_stage(&mut assets, Some(&mut interpreter))?;
    let ripple = effect(&world, owner);
    let before = world.seeded_digest("water-fixture".into());
    let saved = WorldState::capture(&world);
    let cost = saved.retained_bytes();
    assert!(world.detach_actor_model_with_scripts(&mut assets, Some(&mut interpreter), owner)?);
    assert!(world.actors.get(ripple).is_none());
    assert!(world.actors.get(smoke).is_some());
    assert_eq!(world.actors.get(owner).unwrap().ground_water, None);
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("water-fixture".into()), before);
    assert_eq!(effect(&world, owner), ripple);
    assert_eq!(WorldState::capture(&world).retained_bytes(), cost);
    world.remove_actor_with_scripts(&mut assets, Some(&mut interpreter), owner)?;
    assert!(world.actors.get(owner).is_none());
    assert!(world.actors.get(ripple).is_none());
    assert!(world.actors.get(smoke).is_some());
    Ok(())
}

#[test]
fn ground_water_child_particle_refusal_precedes_all_detach_callbacks() -> io::Result<()> {
    let (mut world, mut assets, mut interpreter, owner, smoke) = fixture()?;
    world.ground_water_effects_stage(&mut assets, Some(&mut interpreter))?;
    let ripple = effect(&world, owner);
    let particle_owner = world
        .actor_particle_owners
        .iter_mut()
        .find(|entry| entry.actor == ripple)
        .ok_or_else(|| io::Error::other("attached ripple particle owner absent"))?;
    particle_owner.emitters.push(usize::MAX);
    let before = world.seeded_digest("water-child-refusal".into());
    for _ in 0..2 {
        let error = world
            .detach_actor_model_with_scripts(&mut assets, Some(&mut interpreter), owner)
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(world.actors.get(owner).unwrap().data_attached);
        assert_eq!(effect(&world, owner), ripple);
        assert!(world.actors.get(ripple).unwrap().data_attached);
        assert!(world.actors.get(smoke).is_some());
        assert_eq!(world.seeded_digest("water-child-refusal".into()), before);
    }
    Ok(())
}

#[test]
fn water_fixture_retains_a_valid_motion1_instead_of_an_absent_member() -> io::Result<()> {
    let assets = Assets::new();
    let archive = lycoris_formats::kods::Kods::parse(&assets.animation, 0)?;
    let address = archive
        .internal_address(2)?
        .ok_or_else(|| io::Error::other("water fixture motion1 absent"))?;
    let animation = lycoris_formats::fas::parse(
        &assets.animation[address..],
        64,
        lycoris_formats::fas::Limits::default(),
    )?
    .ok_or_else(|| io::Error::other("water fixture HFAS absent"))?;
    assert_eq!(animation.duration, 40.0);
    assert_eq!(animation.track_count, 0);
    assert_eq!(archive.internal_address(0)?, None);
    Ok(())
}

#[test]
#[ignore = "requires original USA source through LYCORIS_GAME_PATH"]
fn usa_water4014_selector2_contains_the_native_persistent_motion1() -> io::Result<()> {
    use lycoris_formats::{datacenter::DataCenter, fas, kods::Kods, source};
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let source = source::open_source(std::path::Path::new(&path), source::DEFAULT_READ_LIMIT)?;
    let disk = DiskIndex(2140);
    let mut index = DataCenter::load(source.as_ref(), 16 * 1024 * 1024)?;
    let region = index
        .regions_of_disk(disk, source.size(disk)?)?
        .into_iter()
        .find(|region| region.kind == 5)
        .ok_or_else(|| io::Error::other("USA4014 event animation region absent"))?;
    let entry = region
        .entries
        .iter()
        .find(|entry| entry.slot == 2)
        .ok_or_else(|| io::Error::other("USA4014 event selector2 absent"))?;
    assert_eq!((entry.offset, entry.bytes), (43008, 8192));
    let bytes = source.read_range(disk, entry.offset, entry.bytes)?;
    assert_eq!(
        lycoris_core::sha256::Sha256::digest_hex(&bytes),
        "65c60678d8d1d3d819e2dc8c4bb36a0ae443541d061806e7276584a040fd15ce"
    );
    let archive = Kods::parse(&bytes, 0)?;
    assert_eq!(archive.count, 10);
    let address = archive
        .internal_address(2)?
        .ok_or_else(|| io::Error::other("USA4014 selector2 motion1 absent"))?;
    assert_eq!(address, 48);
    assert_eq!(&bytes[address..address + 4], b"FAS\0");
    let animation = fas::parse(&bytes[address..], 64, fas::Limits::default())?
        .ok_or_else(|| io::Error::other("USA4014 selector2 motion1 HFAS absent"))?;
    assert_eq!(animation.duration, 40.0);
    assert_eq!(animation.track_count, 2);
    assert_eq!(animation.controller_count, 12);
    Ok(())
}
