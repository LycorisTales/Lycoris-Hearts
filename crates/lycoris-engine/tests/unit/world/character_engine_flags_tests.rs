use super::*;
use crate::{
    actors::{ActorId, CloneOutcome, CreateOutcome, EngineVisibilityWrite},
    animation_colour::{
        ColourDestination, ColourModelLayout, ColourModelNode, ColourObjectId, ModelColourState,
    },
    animation_driver::TRACK_NAME_BYTES,
    dynamics::NodeChannels,
    particles::{ParticleEvent, ParticleTreeEmitter, math, parameters},
    world::{MapParticlePack, PlaybackPolicy},
};
use lycoris_core::{DiskIndex, GameBuild};
use std::{io, sync::Arc};

const DT: f32 = 1.0 / 60.0;

fn node(parent: i32, category: u8, kind: u8, name: &[u8]) -> [u8; 160] {
    let mut bytes = [0; 160];
    bytes[..2].copy_from_slice(&160u16.to_le_bytes());
    bytes[2..4].copy_from_slice(&0x90u16.to_le_bytes());
    bytes[4..8].copy_from_slice(&parent.to_le_bytes());
    bytes[14] = category;
    bytes[15] = kind;
    for offset in [0x30, 0x44, 0x48, 0x4c, 0x60, 0x74, 0x78, 0x7c] {
        bytes[offset..offset + 4].copy_from_slice(&1.0f32.to_le_bytes());
    }
    bytes[0x90..0x90 + name.len()].copy_from_slice(name);
    bytes
}

/// Root, a box and an emitter under it; with `together`, a second emitter on
/// the first one's engine.
fn package(together: bool) -> Vec<u8> {
    let mut nodes = vec![
        node(-1, 3, 6, b"Root"),
        node(0, 0, 6, b"MoveBox"),
        node(1, 0, 10, b"P_own"),
    ];
    if together {
        nodes.push(node(1, 0, 10, b"P_with"));
    }
    let mut package = b"FSS\0".to_vec();
    package.extend_from_slice(&((32 + 160 * nodes.len() + 4 - 16) as u32).to_le_bytes());
    package.extend_from_slice(&[0; 8]);
    for word in [2u32, 1, nodes.len() as u32, 3] {
        package.extend_from_slice(&word.to_le_bytes());
    }
    for node in nodes {
        package.extend_from_slice(&node);
    }
    package.extend_from_slice(&1u32.to_le_bytes());
    package
}

fn emitter(
    node_index: usize,
    edit: impl FnOnce(&mut parameters::EmitterParameters),
) -> io::Result<ParticleTreeEmitter> {
    let mut bytes = vec![0; parameters::PAYLOAD_BYTES];
    bytes[parameters::offsets::VERSION] = parameters::VERSION;
    bytes[parameters::offsets::CONNECTION] = 2;
    bytes[parameters::offsets::POOL_SIZE..parameters::offsets::POOL_SIZE + 4]
        .copy_from_slice(&8u32.to_le_bytes());
    let mut p = parameters::decode(&bytes, &mut Vec::new())?
        .ok_or_else(|| io::Error::other("engine fixture parameters refused"))?;
    // Two births a Run.
    p.rate = 120.0;
    p.rate_percent = 100.0;
    p.life = parameters::Life::Age;
    p.life_param = 10.0;
    edit(&mut p);
    Ok(ParticleTreeEmitter {
        node_index,
        camera_frame_flags: 0,
        multipass: Default::default(),
        specified_camera: false,
        light_mask: 0,
        parameters: p,
        sequence: Vec::new(),
        loop_mode: lycoris_formats::fisp::LoopMode::Restart,
        mesh: None,
        emitter_matrix: math::IDENTITY,
        engine_matrix: math::IDENTITY,
        engine_inverse: math::IDENTITY,
    })
}

fn pack(tree: Vec<ParticleTreeEmitter>) -> Arc<MapParticlePack> {
    let together = tree.len() > 1;
    Arc::new(MapParticlePack {
        camera_hierarchy: None,
        map: 1663,
        source_address: "engine-flags-test".into(),
        content_digest: "engine-flags-test".into(),
        package: Arc::from(package(together)),
        animation: None,
        names: Vec::new(),
        visibility_nodes: Vec::new(),
        materials: vec![None; tree.len()],
        tree,
        diagnostics: Vec::new(),
    })
}

struct Source(Arc<MapParticlePack>);

impl EventAssets for Source {
    fn actor_particle_pack(
        &mut self,
        _: DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<MapParticlePack>>> {
        Ok(Some(Arc::clone(&self.0)))
    }

    fn actor_node_tree(
        &mut self,
        _: DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<Arc<crate::particles::tree::Hierarchy>>> {
        Ok(Some(Arc::new(crate::particles::tree::hierarchy(
            &self.0.package,
        )?)))
    }
}

/// A character with the effect tree installed and its data attached.
fn fixture(source: &Arc<MapParticlePack>) -> io::Result<(World, ActorId)> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(id) = world.actors.create(
        1152,
        0,
        crate::placement::character_file(1152, GameBuild::Usa),
        0,
    )?
    else {
        return Err(io::Error::other("engine fixture actor not created"));
    };
    let mut tree_source = Source(Arc::clone(source));
    world.install_actor_particle_tree(&mut tree_source, id, DiskIndex(1663), Some(1))?;
    world.actors.get_mut(id).unwrap().data_attached = true;
    Ok((world, id))
}

/// The model's handler objects for the fixture tree, every visibility 1.
fn install_model(world: &mut World, id: ActorId, source: &MapParticlePack) -> io::Result<()> {
    let classes: [(u8, u8, &[u8]); 3] = [(3, 6, b"Root"), (0, 6, b"MoveBox"), (0, 10, b"P_own")];
    let nodes = classes
        .iter()
        .enumerate()
        .map(|(index, &(category, node_type, name))| {
            let object = ColourObjectId {
                tree_offset: 0,
                node: index,
            };
            let mut padded = [0; TRACK_NAME_BYTES];
            padded[..name.len()].copy_from_slice(name);
            ColourModelNode {
                source_node_type: node_type,
                source_group_shadow_volume: false,
                render_flags: 0,
                name_hash: index as u32,
                name: padded,
                object,
                destination: if node_type == 10 {
                    ColourDestination::ParticleEngine(object)
                } else {
                    ColourDestination::Unqualified {
                        category,
                        node_type,
                    }
                },
            }
        })
        .collect();
    let mut model = ModelColourState::new(Arc::new(ColourModelLayout { nodes }))?;
    model
        .bind_particle_tree(&source.tree)
        .map_err(io::Error::other)?;
    let names: Vec<_> = model.layout.nodes.iter().map(|node| node.name).collect();
    let authored = vec![
        NodeChannels {
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            pivot: math::IDENTITY,
            runtime_root: false,
        };
        names.len()
    ];
    let actor = world
        .actors
        .get_mut(id)
        .ok_or_else(|| io::Error::other("engine fixture actor vanished"))?;
    actor.animation.applied.prepare_nodes(&names, &authored)?;
    for node in 0..names.len() {
        actor
            .animation
            .applied
            .write_visibility_for_node(&model, node as u32, 1.0)?;
    }
    actor.animation.colours = Some(model);
    Ok(())
}

fn births(world: &mut World, random: &mut crate::rng::EngineRandom) -> usize {
    world
        .particles
        .tick_with_random(DT, random)
        .events
        .iter()
        .filter(|event| matches!(event, ParticleEvent::Born { .. }))
        .count()
}

/// A no-render character's emitters skip their Run: no birth, no Random and a
/// still clock, while a shown one emits. Shown again, it starts from an empty
/// accumulator, with no backlog of the hidden Runs.
#[test]
fn a_no_render_character_stops_its_emitters_and_restarts_empty() -> io::Result<()> {
    let source = pack(vec![emitter(2, |_| {})?]);
    let mut assets = Source(Arc::clone(&source));
    let (mut world, id) = fixture(&source)?;
    let (mut control, _) = fixture(&source)?;
    let mut random = crate::rng::EngineRandom::from_seed(4);
    let mut control_random = random.clone();

    world.actors.get_mut(id).unwrap().render.no_render = true;
    for _ in 0..3 {
        world.sync_character_engine_flags(&mut assets);
        assert_eq!(births(&mut world, &mut random), 0);
        let draws = world.particles.report().draws;
        assert_eq!((draws.fast, draws.knuth), (0, 0));
    }
    assert_eq!(world.particles.engines[0].draw_flags & 0x41, 0x01);
    assert_eq!(world.particles.emitters[0].age, 0.0);

    control.sync_character_engine_flags(&mut assets);
    let shown = births(&mut control, &mut control_random);
    assert!(shown > 0, "the shown character emits");

    world.actors.get_mut(id).unwrap().render.no_render = false;
    world.sync_character_engine_flags(&mut assets);
    assert_eq!(world.particles.engines[0].draw_flags & 0x41, 0);
    assert_eq!(births(&mut world, &mut random), shown);
    Ok(())
}

/// A together emitter shares its partner's engine and takes no write: the
/// engine follows its own emitter's visibility only.
#[test]
fn a_together_emitter_takes_no_write() -> io::Result<()> {
    let source = pack(vec![
        emitter(2, |_| {})?,
        emitter(3, |p| {
            p.together = true;
            p.partner_node = 2;
        })?,
    ]);
    let mut assets = Source(Arc::clone(&source));
    let (mut world, id) = fixture(&source)?;
    assert_eq!(world.particles.engines.len(), 1);
    world
        .actors
        .get_mut(id)
        .unwrap()
        .engine_visibility
        .push(EngineVisibilityWrite {
            node: 3,
            value: 0.0,
            latch: true,
        });
    world.sync_character_engine_flags(&mut assets);
    assert_eq!(world.particles.engines[0].draw_flags & 0x41, 0);
    world.actors.get_mut(id).unwrap().render.no_render = true;
    world.sync_character_engine_flags(&mut assets);
    assert_eq!(world.particles.engines[0].draw_flags & 0x41, 0x01);
    Ok(())
}

fn camera() -> crate::camera_runtime::CameraFrame {
    crate::camera_runtime::CameraFrame {
        world: crate::dynamics::IDENTITY,
        eye: [0.0; 3],
        target: [0.0, 0.0, 1.0],
        roll: 0.0,
        ratio_27c: 1.0,
        viewport_290: [1760.0, 1840.0, 10.0, 1.0],
        viewport_2a0: [2336.0, 2256.0, 5000.0, 1.0],
        scale_254: 1.0,
        scale_258: 1.0,
        angle_260: 1.0,
        field_274: 1.0,
        flag_3dd: 0,
        shake_3f0: 0.0,
        shake_3f4: 0.0,
        scale_x: 500.0,
        scale_y: 500.0,
        near_z: 10.0,
        centre_284: None,
        centre_288: None,
        depth_3cc: None,
        depth_3d0: None,
        context_3dc: None,
    }
}

/// The culling walk skips a hidden character's engine (`& 0x49`) and leaves
/// its culled bit; shown, the engine in view is tested again.
#[test]
fn a_hidden_character_engine_keeps_its_culled_bit_and_leaves_occlusion() -> io::Result<()> {
    let source = pack(vec![emitter(2, |_| {})?]);
    let mut assets = Source(Arc::clone(&source));
    let (mut world, id) = fixture(&source)?;
    world.camera_system.frame = Some(camera());
    let engine = &mut world.particles.engines[0];
    engine.matrix[3] = [0.0, 0.0, 500.0, 1.0];
    engine.clip_out.centre = [0.0; 3];
    engine.clip_out.radius = 10.0;
    engine.clip_out.culled = true;
    world.actors.get_mut(id).unwrap().render.no_render = true;
    world.run_view_culling(&mut assets)?;
    assert!(world.particles.engines[0].clip_out.culled);
    world.actors.get_mut(id).unwrap().render.no_render = false;
    world.run_view_culling(&mut assets)?;
    assert!(!world.particles.engines[0].clip_out.culled);
    Ok(())
}

/// The handler's visibility call on an emitter goes to its engine: the engine
/// takes bit 0x40, and the emitter object keeps its visibility and bits.
#[test]
fn a_handler_visibility_hide_reaches_the_engine_not_the_emitter() -> io::Result<()> {
    let source = pack(vec![emitter(2, |_| {})?]);
    let mut assets = Source(Arc::clone(&source));
    let (mut world, id) = fixture(&source)?;
    install_model(&mut world, id, &source)?;
    world.handler_set_visibility(&mut assets, id, 0.0, None, false)?;
    let actor = world.actors.get(id).unwrap();
    assert_eq!(
        actor.engine_visibility,
        [EngineVisibilityWrite {
            node: 2,
            value: 0.0,
            latch: true,
        }]
    );
    let emitter = actor.animation.applied.object_fields(2).unwrap();
    assert_eq!(emitter.visibility_200, Some(1.0));
    assert_eq!(emitter.hidden_6c_40, None);
    world.sync_character_engine_flags(&mut assets);
    assert_eq!(world.particles.engines[0].draw_flags & 0x41, 0x40);
    Ok(())
}

/// A visibility track on the emitter object writes the emitter, not its
/// engine: the engine keeps running.
#[test]
fn an_emitter_visibility_track_below_half_leaves_the_engine_running() -> io::Result<()> {
    let source = pack(vec![emitter(2, |_| {})?]);
    let mut assets = Source(Arc::clone(&source));
    let (mut world, id) = fixture(&source)?;
    install_model(&mut world, id, &source)?;
    let actor = world.actors.get_mut(id).unwrap();
    let model = actor.animation.colours.clone().unwrap();
    actor
        .animation
        .applied
        .write_visibility_for_node(&model, 2, 0.25)?;
    actor.animation.applied.mark_visibility_animation(2, true);
    world.sync_character_engine_flags(&mut assets);
    assert_eq!(world.particles.engines[0].draw_flags & 0x41, 0);
    let mut random = crate::rng::EngineRandom::from_seed(4);
    assert!(births(&mut world, &mut random) > 0);
    Ok(())
}

/// A gated engine multiplies its parent's inherited visibility only while it
/// follows its node: under a hidden parent, the following engine stops and
/// the other keeps emitting.
#[test]
fn a_non_following_engine_under_a_hidden_parent_keeps_emitting() -> io::Result<()> {
    for follows in [false, true] {
        let source = pack(vec![emitter(2, |p| {
            p.clip_out.engine_gated = true;
            p.clip_out.engine_inherits = true;
            p.clip_out.engine_parent = follows.then_some(1);
        })?]);
        let mut assets = Source(Arc::clone(&source));
        let (mut world, id) = fixture(&source)?;
        install_model(&mut world, id, &source)?;
        let actor = world.actors.get_mut(id).unwrap();
        let model = actor.animation.colours.clone().unwrap();
        actor
            .animation
            .applied
            .write_visibility_for_node(&model, 1, 0.0)?;
        world.sync_character_engine_flags(&mut assets);
        let hidden = world.particles.engines[0].draw_flags & 0x40 != 0;
        assert_eq!(hidden, follows, "follows {follows}");
        let mut random = crate::rng::EngineRandom::from_seed(4);
        assert_eq!(births(&mut world, &mut random) > 0, !follows);
    }
    Ok(())
}

/// A clone's engines start with the source engines' visibility.
#[test]
fn a_clone_copies_its_sources_engine_record() -> io::Result<()> {
    let source = pack(vec![emitter(2, |_| {})?]);
    let mut assets = Source(Arc::clone(&source));
    let (mut world, id) = fixture(&source)?;
    install_model(&mut world, id, &source)?;
    world.handler_set_visibility(&mut assets, id, 0.0, None, false)?;
    let CloneOutcome::Created(clone) = world.actors.create_clone(id, 0, 0x4000_00F0, 0)? else {
        return Err(io::Error::other("the clone was refused"));
    };
    let source_record = world.actors.get(id).unwrap().engine_visibility.clone();
    assert!(!source_record.is_empty());
    assert_eq!(
        world.actors.get(clone).unwrap().engine_visibility,
        source_record
    );
    Ok(())
}
