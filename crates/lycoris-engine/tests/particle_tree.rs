use lycoris_engine::particles::{ParticleTreeEmitter, ParticleWorld, math, parameters};
use lycoris_formats::fisp::LoopMode;
use std::io;

fn emitter(node_index: usize, together: bool, partner: i32) -> io::Result<ParticleTreeEmitter> {
    let mut payload = vec![0; parameters::PAYLOAD_BYTES];
    payload[parameters::offsets::VERSION] = parameters::VERSION;
    payload[parameters::offsets::POOL_SIZE..parameters::offsets::POOL_SIZE + 4]
        .copy_from_slice(&4u32.to_le_bytes());
    payload[parameters::offsets::TOGETHER] = u8::from(together);
    payload[parameters::offsets::PARTNER_NODE..parameters::offsets::PARTNER_NODE + 4]
        .copy_from_slice(&partner.to_le_bytes());
    let decoded = parameters::decode(&payload, &mut Vec::new())?
        .ok_or_else(|| io::Error::other("synthetic emitter was refused"))?;
    Ok(ParticleTreeEmitter {
        node_index,
        camera_frame_flags: 0,
        multipass: Default::default(),
        light_mask: 0,
        parameters: decoded,
        sequence: Vec::new(),
        loop_mode: LoopMode::from_byte(0),
        mesh: None,
        emitter_matrix: math::IDENTITY,
        engine_matrix: math::IDENTITY,
        engine_inverse: math::IDENTITY,
    })
}

#[test]
fn together_can_precede_its_engine_owner_without_creating_an_extra_pool() -> io::Result<()> {
    let mut tree = vec![
        emitter(7, false, -1)?,
        emitter(9, true, 12)?,
        emitter(12, false, -1)?,
    ];
    tree[1].emitter_matrix[3][0] = 20.0;
    tree[2].engine_matrix[3][0] = 40.0;
    tree[2].engine_inverse[3][0] = -40.0;
    let mut world = ParticleWorld::new(3, 9);
    let created = world.add_tree(&tree)?;
    assert_eq!(created, [0, 1, 2]);
    assert_eq!(world.engines.len(), 2);
    assert_eq!(world.emitters[1].engine, world.emitters[2].engine);
    assert_ne!(world.emitters[0].engine, world.emitters[1].engine);
    assert_eq!(world.emitters[1].frame.emitter[3][0], 20.0);
    assert_eq!(world.emitters[1].frame.engine_inverse[3][0], -40.0);
    assert_eq!(world.engines[1].matrix[3][0], 40.0);
    assert_eq!(world.emitters[1].accumulator, 0.0);
    Ok(())
}

#[test]
fn invalid_partner_does_not_leave_a_partial_tree() -> io::Result<()> {
    let mut world = ParticleWorld::new(3, 9);
    world.add_tree(&[emitter(0, false, -1)?])?;
    let before = world.random().parts();
    let error = world.add_tree(&[emitter(7, false, -1)?, emitter(9, true, 900)?]);
    assert!(error.is_err_and(|error| error.to_string().contains("unresolved engine owner 900")));
    assert_eq!(world.emitters.len(), 1);
    assert_eq!(world.engines.len(), 1);
    // No birth or emission-clock advance happened during construction.
    assert_eq!(world.random().parts(), before);
    Ok(())
}

#[test]
fn hidden_engine_keeps_live_pool_rng_and_matrices_then_reshows_current_particles() -> io::Result<()>
{
    let mut node = emitter(1, false, -1)?;
    node.parameters.rate = 120.0;
    node.parameters.rate_percent = 75.0;
    node.parameters.life = parameters::Life::Age;
    node.parameters.life_param = 0.15;
    let mut visible = ParticleWorld::new(5, 9);
    visible.add_tree(&[node])?;
    for _ in 0..3 {
        visible.tick(1.0 / 60.0);
    }
    assert!(visible.live_elements() > 0);
    let mut hidden = visible.clone();
    assert!(hidden.set_engine_visibility(0, 0x40));
    let mut drawn = Vec::new();
    hidden.sprite_elements(100, &mut drawn);
    assert!(
        drawn.is_empty(),
        "hiding must omit already-live elements immediately"
    );
    for tick in 0..12 {
        let mut matrix = math::IDENTITY;
        matrix[3][0] = tick as f32;
        visible.set_live_frame(0, matrix, Some(matrix));
        hidden.set_live_frame(0, matrix, Some(matrix));
        visible.tick(1.0 / 60.0);
        hidden.tick(1.0 / 60.0);
        assert_eq!(visible.random().parts(), hidden.random().parts());
        assert_eq!(visible.report().events, hidden.report().events);
        assert_eq!(visible.report().draws, hidden.report().draws);
        assert_eq!(
            visible.engines[0].pool.position,
            hidden.engines[0].pool.position
        );
        assert_eq!(
            visible.engines[0].pool.travel,
            hidden.engines[0].pool.travel
        );
        assert_eq!(visible.engines[0].matrix, hidden.engines[0].matrix);
        hidden.world_sprite_elements(100, &mut drawn);
        assert!(drawn.is_empty());
    }
    assert!(hidden.set_engine_visibility(0, 0));
    hidden.world_sprite_elements(100, &mut drawn);
    let mut control = Vec::new();
    visible.world_sprite_elements(100, &mut control);
    assert!(!control.is_empty());
    assert_eq!(
        drawn, control,
        "show reveals the current, continuously simulated pool"
    );
    Ok(())
}

#[test]
fn together_visibility_cannot_mutate_its_partners_engine() -> io::Result<()> {
    let mut world = ParticleWorld::new(0, 0);
    world.add_tree(&[emitter(1, false, -1)?, emitter(2, true, 1)?])?;
    assert!(!world.set_engine_visibility(1, 0x41));
    assert_eq!(world.engines[0].draw_flags, 0);
    assert!(world.set_engine_visibility(0, 0x40));
    assert!(!world.set_engine_visibility(1, 0));
    assert_eq!(world.engines[0].draw_flags, 0x40);
    // A clone/checkpoint preserves visibility; removing another tree preserves
    // the surviving engine's state while remapping emitter indices.
    let extra = world.add_tree(&[emitter(8, false, -1)?])?;
    let mut restored = world.clone();
    restored.remove_tree(&extra)?;
    assert_eq!(restored.engines[0].draw_flags, 0x40);
    Ok(())
}

#[test]
fn map_without_saf_composes_recursive_named_and_whole_background_visibility() -> io::Result<()> {
    use lycoris_engine::{
        background::{VisibilityRequest, VisibilityTarget},
        world::{EventAssets, MapParticlePack, ParticleVisibilityNode, PlaybackPolicy, World},
    };
    use std::sync::Arc;
    fn name(value: &[u8]) -> [u8; 16] {
        let mut result = [0; 16];
        result[..value.len()].copy_from_slice(value);
        result
    }
    fn write(world: &mut World, prefix: &[u8], value: f32, children: bool) -> io::Result<()> {
        world.map.visibility.push(
            VisibilityRequest {
                slot: 0,
                target: VisibilityTarget::Named,
                value,
                with_children: children,
                light_shadow_mode: None,
                name: name(prefix),
                name_len: prefix.len(),
            },
            100,
        )
    }
    struct Assets(Arc<MapParticlePack>);
    impl EventAssets for Assets {
        fn map_particle_pack(&mut self, _: u32) -> io::Result<Option<Arc<MapParticlePack>>> {
            Ok(Some(Arc::clone(&self.0)))
        }
        // Deliberately no SAF/sample_map_particles: visibility must still run.
    }
    let mut node = emitter(1, false, -1)?;
    node.parameters.rate = 60.0;
    node.parameters.rate_percent = 100.0;
    node.parameters.life = parameters::Life::Never;
    let mut assets = Assets(Arc::new(MapParticlePack {
        camera_hierarchy: None,
        map: 6,
        source_address: "fixture/no-saf".into(),
        content_digest: "fixture".into(),
        package: Arc::new(Vec::new()),
        animation: None,
        tree: vec![node],
        names: vec![name(b"SparkA")],
        visibility_nodes: vec![
            ParticleVisibilityNode {
                name: name(b"Group"),
                parent: None,
                accepts_named_visibility: true,
            },
            ParticleVisibilityNode {
                name: name(b"SparkA"),
                parent: Some(0),
                accepts_named_visibility: true,
            },
        ],
        materials: vec![None],
        diagnostics: Vec::new(),
    }));
    let mut world = World::new(lycoris_core::GameBuild::Usa, PlaybackPolicy::default());
    world.map.displayed = Some(6);
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(world.particles.live_elements(), 1);
    // A parent match only descends when the command requested children.
    write(&mut world, b"Gro", 0.0, false)?;
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(world.particles.engines[0].draw_flags, 0);
    write(&mut world, b"Gro", 0.0, true)?;
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(world.particles.engines[0].draw_flags, 0x40);
    assert_eq!(world.particles.emit_rate(0), Some(60.0));
    assert_eq!(world.particles.live_elements(), 3);
    let mut drawn = Vec::new();
    world.particles.sprite_elements(100, &mut drawn);
    assert!(drawn.is_empty());

    world.map.visibility.set_display(0, false);
    write(&mut world, b"Spark", 1.0, false)?;
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(world.particles.engines[0].draw_flags, 1);
    world.map.visibility.set_display(0, true);
    write(&mut world, b"SparkA", 0.0, false)?;
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(world.particles.engines[0].draw_flags, 0x40);
    // The next recursive show wins in stream order and reveals the live pool.
    write(&mut world, b"Group", 1.0, true)?;
    world.run_actors(&mut assets, 1.0)?;
    world.particles.sprite_elements(100, &mut drawn);
    assert_eq!(drawn.len(), world.particles.live_elements());
    assert!(!drawn.is_empty());
    // The explicit override clears both draw bits without changing rate state.
    write(&mut world, b"", 0.0, true)?;
    world.map.visibility.set_display(0, false);
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(world.particles.engines[0].draw_flags, 0x41);
    world.policy.map_particle_visibility = false;
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(world.particles.engines[0].draw_flags, 0);
    assert_eq!(world.particles.emit_rate(0), Some(60.0));
    Ok(())
}

#[test]
fn allocation_refusal_rolls_back_every_new_pool() -> io::Result<()> {
    let mut world = ParticleWorld::new(3, 9);
    world.add_tree(&[emitter(0, false, -1)?])?;
    let mut invalid = emitter(9, false, -1)?;
    invalid.parameters.pool_size = u32::MAX;
    assert!(world.add_tree(&[emitter(7, false, -1)?, invalid]).is_err());
    assert_eq!(world.emitters.len(), 1);
    assert_eq!(world.engines.len(), 1);
    Ok(())
}

#[test]
fn draw_uses_live_engine_matrix_without_mutating_stored_particle() -> io::Result<()> {
    let mut tree = emitter(1, false, -1)?;
    tree.sequence.push(lycoris_formats::fisp::SpriteRecord {
        p0: [-1.0, -1.0, 0.0, 1.0],
        p1: [1.0, 1.0, 0.0, 0.0],
        st0: [0.0, 0.0, 1.0, 0.0],
        st1: [1.0, 1.0, 0.0, 0.0],
        rgba: [0.5, 0.25, 1.0, 0.5],
    });

    tree.engine_matrix[3] = [10.0, 20.0, 30.0, 1.0];
    let mut world = ParticleWorld::new(3, 9);
    world.add_tree(&[tree])?;
    let slot = world.engines[0]
        .pool
        .allocate()
        .ok_or_else(|| io::Error::other("new pool has no slot"))?;
    world.engines[0].pool.position[slot] = [1.0, 2.0, 3.0, 1.0];
    world.engines[0].pool.colour[slot] = [200.0, 100.0, 80.0, 128.0];
    let mut drawn = Vec::new();
    world.world_sprite_elements(16, &mut drawn);
    assert_eq!(drawn[0].position, [11.0, 22.0, 33.0, 1.0]);
    assert_eq!(drawn[0].element_colour, [200.0, 100.0, 80.0, 128.0]);
    assert_eq!(drawn[0].colour, [100.0, 25.0, 80.0, 64.0]);
    world.engines[0].matrix[3][0] = 100.0;
    world.world_sprite_elements(16, &mut drawn);
    assert_eq!(drawn[0].position, [101.0, 22.0, 33.0, 1.0]);
    assert_eq!(world.engines[0].pool.position[slot], [1.0, 2.0, 3.0, 1.0]);
    Ok(())
}

#[test]
fn tree_retirement_rebases_other_live_owners_without_resetting_rng() -> io::Result<()> {
    let mut world = ParticleWorld::new(3, 9);
    let removed = world.add_tree(&[emitter(0, false, -1)?, emitter(1, true, 0)?])?;
    let kept = world.add_tree(&[emitter(2, false, -1)?])?;
    let engine = world.emitters[kept[0]].engine;
    let slot = world.engines[engine]
        .pool
        .allocate()
        .ok_or_else(|| io::Error::other("missing slot"))?;
    world.engines[engine].pool.owner[slot] = u16::try_from(kept[0]).map_err(io::Error::other)?;
    world.engines[engine].pool.position[slot] = [5.0, 6.0, 7.0, 1.0];
    let _ = world.random_mut().unit();
    let random = world.random().parts();
    let mapping = world.remove_tree(&removed)?;
    assert_eq!(mapping, [None, None, Some(0)]);
    assert_eq!(world.emitters.len(), 1);
    assert_eq!(world.engines.len(), 1);
    assert_eq!(world.emitters[0].engine, 0);
    assert_eq!(world.engines[0].pool.owner[slot], 0);
    assert_eq!(world.engines[0].pool.position[slot], [5.0, 6.0, 7.0, 1.0]);
    assert_eq!(world.random().parts(), random);
    Ok(())
}

#[test]
fn displayed_map_constructs_runs_once_and_releases_particles_on_transition() -> io::Result<()> {
    use lycoris_engine::world::{EventAssets, MapParticlePack, PlaybackPolicy, World};
    use std::sync::Arc;
    struct Assets {
        pack: Arc<MapParticlePack>,
        calls: usize,
    }
    impl EventAssets for Assets {
        fn map_particle_pack(&mut self, map: u32) -> io::Result<Option<Arc<MapParticlePack>>> {
            self.calls += 1;
            Ok((map == 6).then(|| Arc::clone(&self.pack)))
        }
    }
    let mut node = emitter(37, false, -1)?;
    node.parameters.rate = 60.0;
    node.parameters.rate_percent = 100.0;
    node.parameters.life_param = 100.0;
    let mut assets = Assets {
        pack: Arc::new(MapParticlePack {
            camera_hierarchy: None,
            map: 6,
            source_address: "fixture/3~0".to_owned(),
            content_digest: "fixture".to_owned(),
            package: Arc::new(Vec::new()),
            animation: None,
            names: Vec::new(),
            visibility_nodes: Vec::new(),
            tree: vec![node],
            materials: vec![None],
            diagnostics: Vec::new(),
        }),
        calls: 0,
    };
    let mut world = World::new(lycoris_core::GameBuild::Debug, PlaybackPolicy::default());
    world.map.displayed = Some(6);
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(world.particles.emitters.len(), 1);
    assert_eq!(world.subsystems.particle_births, 1);
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(assets.calls, 1);
    assert_eq!(world.subsystems.particle_births, 2);
    let random = world.particles.random().parts();
    world.map.displayed = Some(7);
    world.run_actors(&mut assets, 1.0)?;
    assert!(world.particles.emitters.is_empty());
    assert!(world.particles.engines.is_empty());
    assert!(world.map_particle_owner.is_none());
    assert_eq!(world.particles.random().parts(), random);
    world.policy.particle_authored_map_frames = false;
    world.map.displayed = Some(6);
    world.run_actors(&mut assets, 1.0)?;
    assert!(world.map_particle_owner.is_none());
    assert!(world.particles.emitters.is_empty());
    assert!(PlaybackPolicy::knobs().iter().any(|knob| {
        knob.name == "particle_authored_map_frames"
            && knob.default == "true"
            && knob
                .reason
                .contains("map SAF updates live attachment matrices")
            && knob.reason.contains("camera-relative frame writers")
    }));
    Ok(())
}

#[test]
fn unsupported_map_tree_policy_continues_once_or_returns_typed_refusal() -> io::Result<()> {
    use lycoris_engine::world::{
        EventAssets, MapParticlePack, MapParticleRefusal, PlaybackPolicy, World,
    };
    use std::sync::Arc;
    struct Assets {
        calls: usize,
    }
    impl EventAssets for Assets {
        fn map_particle_pack(&mut self, _: u32) -> io::Result<Option<Arc<MapParticlePack>>> {
            self.calls += 1;
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                MapParticleRefusal { renderer: 0 },
            ))
        }
    }
    for skip in [true, false] {
        let mut assets = Assets { calls: 0 };
        let mut world = World::new(
            lycoris_core::GameBuild::Debug,
            PlaybackPolicy {
                particle_unsupported_tree_skip: skip,
                ..PlaybackPolicy::default()
            },
        );
        world.map.displayed = Some(501);
        let result = world.run_actors(&mut assets, 1.0);
        if skip {
            result?;
            assert_eq!(world.particle_observed_map, Some(501));
            world.run_actors(&mut assets, 1.0)?;
            assert_eq!(assets.calls, 1, "observed refusal is not decoded every Run");
        } else {
            let error = result
                .err()
                .ok_or_else(|| io::Error::other("strict policy continued"))?;
            assert!(
                error
                    .get_ref()
                    .and_then(|error| error.downcast_ref::<MapParticleRefusal>())
                    .is_some()
            );
            assert_eq!(world.particle_observed_map, None);
        }
        assert!(world.particles.emitters.is_empty());
        assert!(world.map_particle_owner.is_none());
        assert!(world.diagnostics().iter().any(|event| {
            event.code == "session.particles.unsupported_tree"
                && event.message.contains("renderer 0 has no runtime owner")
                && event
                    .message
                    .contains(&format!("particle_unsupported_tree_skip={skip}"))
                && event.message.contains("whole map particle tree")
        }));
    }
    Ok(())
}

#[test]
fn unsupported_tree_policy_never_swallows_source_or_format_errors() -> io::Result<()> {
    use lycoris_engine::world::{EventAssets, MapParticlePack, PlaybackPolicy, World};
    use std::sync::Arc;
    struct Assets(io::ErrorKind);
    impl EventAssets for Assets {
        fn map_particle_pack(&mut self, _: u32) -> io::Result<Option<Arc<MapParticlePack>>> {
            Err(io::Error::new(self.0, "source or format failure"))
        }
    }
    for kind in [
        io::ErrorKind::InvalidData,
        io::ErrorKind::UnexpectedEof,
        io::ErrorKind::Unsupported,
    ] {
        let mut world = World::new(lycoris_core::GameBuild::Debug, PlaybackPolicy::default());
        world.map.displayed = Some(501);
        let error = world
            .run_actors(&mut Assets(kind), 1.0)
            .err()
            .ok_or_else(|| io::Error::other("source error swallowed"))?;
        assert_eq!(error.kind(), kind);
        assert_eq!(world.particle_observed_map, None);
        assert!(world.map_particle_owner.is_none());
    }
    Ok(())
}

#[test]
fn the_row_vector_inverse_undoes_its_own_transform() {
    // A quarter turn about +y with a translation, in the row-vector layout
    // `math::transform` consumes.
    let matrix: lycoris_engine::particles::Matrix = [
        [0.0, 0.0, -1.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
        [10.0, -3.0, 7.0, 1.0],
    ];
    let inverse = math::inverse_rotate(&matrix);
    for point in [[1.0, 2.0, 3.0, 1.0], [0.0, 0.0, 0.0, 1.0]] {
        let round = math::transform(math::transform(point, &matrix), &inverse);
        for lane in 0..3 {
            assert!(
                (round[lane] - point[lane]).abs() < 1e-4,
                "{round:?} != {point:?}"
            );
        }
    }
    // The transpose is an involution and swaps the two conventions: the
    // translation moves between row 3 and column 3.
    let column = math::transpose(&matrix);
    assert_eq!(column[0][3], 10.0);
    assert_eq!(math::transpose(&column), matrix);
}

#[test]
fn emit_now_places_a_burst_at_the_requested_world_origin() -> io::Result<()> {
    let mut world = ParticleWorld::new(0, 0);
    let mut entry = emitter(0, false, -1)?;
    entry.emitter_matrix = math::IDENTITY;
    entry.emitter_matrix[3] = [1000.0, 0.0, 0.0, 1.0];
    entry.engine_matrix = math::IDENTITY;
    entry.engine_inverse = math::IDENTITY;
    let created = world.add_tree(std::slice::from_ref(&entry))?;
    let index = *created
        .first()
        .ok_or_else(|| io::Error::other("no emitter was created"))?;

    assert_eq!(world.emit_now(index, 3, Some([5.0, 6.0, 7.0])), 3);
    let mut rows = Vec::new();
    world.world_sprite_elements(64, &mut rows);
    assert_eq!(rows.len(), 3);
    for row in &rows {
        assert!(
            (row.position[0] - 5.0).abs() < 1e-4
                && (row.position[1] - 6.0).abs() < 1e-4
                && (row.position[2] - 7.0).abs() < 1e-4,
            "the caller's vector replaces the emitter's own translation: {:?}",
            row.position
        );
    }

    assert_eq!(world.emit_now(index, 1, None), 1);
    world.world_sprite_elements(64, &mut rows);
    assert!(
        rows.iter()
            .any(|row| (row.position[0] - 1000.0).abs() < 1e-4),
        "{rows:?}"
    );
    Ok(())
}

fn shaped_emitter(
    node_index: usize,
    pool: u32,
    edit: impl FnOnce(&mut [u8]),
) -> io::Result<ParticleTreeEmitter> {
    let mut payload = vec![0; parameters::PAYLOAD_BYTES];
    payload[parameters::offsets::VERSION] = parameters::VERSION;
    payload[parameters::offsets::POOL_SIZE..parameters::offsets::POOL_SIZE + 4]
        .copy_from_slice(&pool.to_le_bytes());
    payload[parameters::offsets::RATE_PERCENT..parameters::offsets::RATE_PERCENT + 4]
        .copy_from_slice(&100.0f32.to_le_bytes());
    edit(&mut payload);
    let decoded = parameters::decode(&payload, &mut Vec::new())?
        .ok_or_else(|| io::Error::other("synthetic emitter was refused"))?;
    Ok(ParticleTreeEmitter {
        node_index,
        camera_frame_flags: 0,
        multipass: Default::default(),
        light_mask: 0,
        parameters: decoded,
        sequence: Vec::new(),
        loop_mode: LoopMode::from_byte(0),
        mesh: None,
        emitter_matrix: math::IDENTITY,
        engine_matrix: math::IDENTITY,
        engine_inverse: math::IDENTITY,
    })
}

fn put_f32(payload: &mut [u8], at: usize, value: f32) {
    payload[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

#[test]
fn a_dying_particle_bursts_into_its_inherit_target() -> io::Result<()> {
    // Node 1: the rocket. Life mode 0 (age) with a 0.5 s parameter, the
    // inherit block enabled onto node 2 with 80 particles, position and colour
    // inherited (flag bits 1 and 8, exactly 407/2's `+0x71`/`+0x74`).
    let mut rocket = shaped_emitter(1, 10, |payload| {
        payload[parameters::offsets::LIFE_MODE] = 0;
        put_f32(payload, parameters::offsets::LIFE_PARAM, 0.5);
        put_f32(payload, parameters::offsets::COLOUR, 255.0);
        put_f32(payload, parameters::offsets::COLOUR + 4, 128.0);
        put_f32(payload, parameters::offsets::COLOUR + 8, 64.0);
        put_f32(payload, parameters::offsets::COLOUR + 12, 128.0);
        payload[parameters::offsets::INHERIT_NODE..parameters::offsets::INHERIT_NODE + 4]
            .copy_from_slice(&2i32.to_le_bytes());
        payload[parameters::offsets::INHERIT_ENABLE] = 1;
        payload[parameters::offsets::INHERIT_COUNT] = 80;
        payload[parameters::offsets::INHERIT_FLAG_BITS[0]] = 1;
        payload[parameters::offsets::INHERIT_FLAG_BITS[3]] = 1;
    })?;

    rocket.engine_matrix[3] = [100.0, 200.0, 300.0, 1.0];
    let burst = shaped_emitter(2, 1000, |payload| {
        // 407/2's burst emitters use life mode 2, the alpha test.
        payload[parameters::offsets::LIFE_MODE] = 2;
        put_f32(payload, parameters::offsets::COLOUR, 100.0);
        put_f32(payload, parameters::offsets::COLOUR + 4, 100.0);
        put_f32(payload, parameters::offsets::COLOUR + 8, 100.0);
        put_f32(payload, parameters::offsets::COLOUR + 12, 100.0);
    })?;

    let mut world = ParticleWorld::new(0, 0);
    let created = world.add_tree(&[rocket, burst])?;
    let (&rocket_index, &burst_index) = (
        created
            .first()
            .ok_or_else(|| io::Error::other("no rocket"))?,
        created.get(1).ok_or_else(|| io::Error::other("no burst"))?,
    );
    let rocket_engine = world.emitters[rocket_index].engine;
    let burst_engine = world.emitters[burst_index].engine;
    assert_eq!(
        world.engines[rocket_engine].inherit.map(|b| b.emitter),
        Some(burst_index),
        "create tree's second pass resolves the node index to the emitter"
    );
    assert!(world.engines[burst_engine].inherit.is_none());

    assert_eq!(world.emit_now(rocket_index, 1, None), 1);
    assert_eq!(world.engines[burst_engine].pool.live(), 0);
    // 0.6 s takes the rocket past its 0.5 s life.
    world.tick(0.6);
    assert_eq!(world.engines[rocket_engine].pool.live(), 0);
    assert_eq!(
        world.engines[burst_engine].pool.live(),
        80,
        "the death arm asks the target emitter for SetEmitNumber particles"
    );
    let mut rows = Vec::new();
    world.world_sprite_elements(4096, &mut rows);
    let born: Vec<_> = rows
        .iter()
        .filter(|row| row.engine == burst_engine)
        .collect();
    assert_eq!(born.len(), 80);
    for row in &born {
        assert!(
            (row.position[0] - 100.0).abs() < 1e-3
                && (row.position[1] - 200.0).abs() < 1e-3
                && (row.position[2] - 300.0).abs() < 1e-3,
            "flag bit 1 puts the burst at the dead element's world point: {:?}",
            row.position
        );

        let colour = row.element_colour;
        assert!((colour[0] - 100.0).abs() < 1e-2, "{colour:?}");
        assert!(
            (colour[1] - 100.0 * 128.0 / 255.0).abs() < 1e-2,
            "{colour:?}"
        );
        assert!(
            (colour[2] - 100.0 * 64.0 / 255.0).abs() < 1e-2,
            "{colour:?}"
        );
        assert!((colour[3] - 100.0).abs() < 1e-2, "{colour:?}");
    }
    Ok(())
}

/// The other half of the same law: a live element hands particles to the
/// repeat emitter every `SSFPARTICLE+0x90` seconds, which is how 407/2's
/// `P_FwC` comet head fills the 300-slot `P_FwD` trail with an authored rate
/// of zero.
#[test]
fn a_repeat_cycle_feeds_its_target_and_resets_the_countdown() -> io::Result<()> {
    let head = shaped_emitter(5, 10, |payload| {
        payload[parameters::offsets::REPEAT_NODE..parameters::offsets::REPEAT_NODE + 4]
            .copy_from_slice(&6i32.to_le_bytes());
        payload[parameters::offsets::REPEAT_ENABLE] = 1;
        payload[parameters::offsets::REPEAT_COUNT] = 2;
        payload[parameters::offsets::REPEAT_FLAG_BITS[0]] = 1;
        put_f32(payload, parameters::offsets::REPEAT_CYCLE, 0.05);
        put_f32(payload, parameters::offsets::REPEAT_SPEED_RATE, 1.0);
        // Life mode 2 is the alpha test; a fully opaque element never dies of
        // it, so this measures the repeat alone.
        payload[parameters::offsets::LIFE_MODE] = 2;
        put_f32(payload, parameters::offsets::COLOUR + 12, 255.0);
    })?;
    let trail = shaped_emitter(6, 300, |payload| {
        payload[parameters::offsets::LIFE_MODE] = 2;
        put_f32(payload, parameters::offsets::COLOUR + 12, 255.0);
    })?;
    let mut world = ParticleWorld::new(0, 0);
    let created = world.add_tree(&[head, trail])?;
    let (&head_index, &trail_index) = (
        created.first().ok_or_else(|| io::Error::other("no head"))?,
        created.get(1).ok_or_else(|| io::Error::other("no trail"))?,
    );
    let head_engine = world.emitters[head_index].engine;
    let trail_engine = world.emitters[trail_index].engine;
    assert_eq!(
        world.engines[head_engine].repeat.map(|b| b.emitter),
        Some(trail_index)
    );
    assert_eq!(
        world.engines[head_engine].repeat.map(|b| b.cycle),
        Some(0.05)
    );

    assert_eq!(world.emit_now(head_index, 1, None), 1);

    world.tick(0.01);
    assert_eq!(world.engines[trail_engine].pool.live(), 2);
    let countdown = world.engines[head_engine].pool.velocity[0][3];
    assert!(
        (countdown - 0.05).abs() < 1e-6,
        "RepeatInherit's tail writes +0x3C back into the lane: {countdown}"
    );
    // Four more 0.01 s Runs walk it back to zero and fire once more.
    for _ in 0..5 {
        world.tick(0.01);
    }
    assert_eq!(world.engines[trail_engine].pool.live(), 4);
    Ok(())
}

/// A node index the tree has no particle node for is named, not pointed at
/// whatever object happens to sit there.
#[test]
fn an_inherit_target_outside_the_tree_is_reported() -> io::Result<()> {
    let lone = shaped_emitter(1, 8, |payload| {
        payload[parameters::offsets::INHERIT_NODE..parameters::offsets::INHERIT_NODE + 4]
            .copy_from_slice(&77i32.to_le_bytes());
        payload[parameters::offsets::INHERIT_ENABLE] = 1;
        payload[parameters::offsets::INHERIT_COUNT] = 4;
        payload[parameters::offsets::INHERIT_FLAG_BITS[0]] = 1;
    })?;
    let mut world = ParticleWorld::new(0, 0);
    world.add_tree(std::slice::from_ref(&lone))?;
    assert!(world.engines[0].inherit.is_none());
    let reported = world.take_diagnostics();
    assert!(
        reported.iter().any(|diagnostic| matches!(
            diagnostic,
            lycoris_engine::particles::Diagnostic::UnresolvedInheritTarget {
                node: 77,
                repeat: false
            }
        )),
        "{reported:?}"
    );
    Ok(())
}

#[test]
fn a_map_transition_renumbers_the_actor_trees_that_survive_it() -> io::Result<()> {
    use lycoris_engine::world::{EventAssets, MapParticlePack, PlaybackPolicy, World};
    use std::sync::Arc;
    struct Assets(Arc<MapParticlePack>);
    impl EventAssets for Assets {
        fn map_particle_pack(&mut self, map: u32) -> io::Result<Option<Arc<MapParticlePack>>> {
            Ok((map == 6).then(|| Arc::clone(&self.0)))
        }
    }
    let mut assets = Assets(Arc::new(MapParticlePack {
        camera_hierarchy: None,
        map: 6,
        source_address: "fixture/3~0".to_owned(),
        content_digest: "fixture".to_owned(),
        package: Arc::new(Vec::new()),
        animation: None,
        names: Vec::new(),
        visibility_nodes: Vec::new(),
        tree: vec![emitter(37, false, -1)?, emitter(39, false, -1)?],
        materials: vec![None, None],
        diagnostics: Vec::new(),
    }));
    let mut world = World::new(lycoris_core::GameBuild::Debug, PlaybackPolicy::default());
    world.map.displayed = Some(6);
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(world.particles.emitters.len(), 2);

    // A live actor, so its tree survives `actor_particle_trees_stage`'s own
    // retirement pass. Its effect tree is installed after the map's and takes
    // emitter indices 2 and 3.
    let file = lycoris_engine::placement::character_file(1061, lycoris_core::GameBuild::Usa)
        .ok_or_else(|| io::Error::other("character 1061 has no file"))?;
    let id = match world.actors.create(1061, 0, Some(file), 0)? {
        lycoris_engine::actors::CreateOutcome::Created(id) => id,
        other => return Err(io::Error::other(format!("no actor slot: {other:?}"))),
    };
    if let Some(entry) = world.actors.get_mut(id) {
        entry.data_attached = true;
    }
    let actor = world
        .particles
        .add_tree(&[emitter(1, false, -1)?, emitter(2, false, -1)?])?;
    assert_eq!(actor, vec![2, 3]);
    world
        .actor_particle_owners
        .push(lycoris_engine::world::ActorParticleOwner {
            actor: id,
            disk: file.disk,
            selector: None,
            pack: None,
            particle_tree_refused: false,
            emitters: actor,
            names: Vec::new(),
            skeleton: None,
            track_nodes: Vec::new(),
            track_clip: None,
            drives: Vec::new(),
            particle_pose_sample: u64::MAX,
        });

    world.map.displayed = Some(7);
    world.run_actors(&mut assets, 1.0)?;
    assert!(world.map_particle_owner.is_none());
    assert_eq!(
        world.particles.emitters.len(),
        2,
        "only the map's two emitters are retired"
    );
    assert_eq!(
        world.actor_particle_owners[0].emitters,
        vec![0, 1],
        "the surviving actor tree is renumbered onto the compacted array"
    );
    for (index, emitter) in world.particles.emitters.iter().enumerate() {
        assert!(emitter.engine < world.particles.engines.len());
        assert!(
            world.particles.engines[emitter.engine]
                .emitters
                .contains(&index)
        );
    }
    Ok(())
}

#[test]
fn an_animated_rate_is_a_sticky_field_and_the_clock_law_is_the_consoles() -> io::Result<()> {
    let mut tree = emitter(1, false, -1)?;
    tree.parameters.pool_size = 64;
    tree.parameters.rate = 0.0;
    tree.parameters.rate_percent = 100.0;
    let mut world = ParticleWorld::new(0, 0);
    let created = world.add_tree(&[tree])?;
    let index = *created
        .first()
        .ok_or_else(|| io::Error::other("no emitter was created"))?;

    // An authored rate of zero emits nothing, however long it runs.
    for _ in 0..8 {
        world.tick(1.0 / 60.0);
    }
    assert_eq!(world.engines[0].pool.live(), 0);
    assert_eq!(world.emit_rate(index), Some(0.0));

    // The handler's store, verbatim.
    assert!(world.set_emit_rate(index, Some(45.0), None));
    assert_eq!(world.emit_rate(index), Some(45.0));
    let mut births = Vec::new();
    for _ in 0..8 {
        let report = world.tick(1.0 / 60.0);
        births.push(
            report
                .events
                .iter()
                .filter(|event| {
                    matches!(event, lycoris_engine::particles::ParticleEvent::Born { .. })
                })
                .count(),
        );
    }
    assert_eq!(births, vec![0, 1, 1, 1, 0, 1, 1, 1]);

    // It is a field, not a per-tick argument: nothing restores
    // `SSFPARTICLE+0xA4` when the channel stops driving it, which is why the
    // world writes it every Run a bound track carries one.
    assert_eq!(world.emit_rate(index), Some(45.0));
    // And an out-of-range value is stored as it is: the arm clamps nothing.
    assert!(world.set_emit_rate(index, Some(-3.0), Some(250.0)));
    assert_eq!(world.emit_rate(index), Some(-3.0));
    let report = world.tick(1.0 / 60.0);
    assert!(
        !report
            .events
            .iter()
            .any(|event| matches!(event, lycoris_engine::particles::ParticleEvent::Born { .. })),
        "a negative rate drives the accumulator below 1.0, so the clock never calls Emit"
    );
    // A write naming no emitter reaches nothing.
    assert!(!world.set_emit_rate(99, Some(1.0), None));
    Ok(())
}

#[test]
fn the_particle_sampler_is_handed_backgroundprocess_00287b1c_play_records() -> io::Result<()> {
    use lycoris_engine::world::{
        EventAssets, MapParticlePack, PlaybackPolicy, World, map_object_animation, map_particles,
    };
    use std::sync::Arc;
    #[derive(Default)]
    struct Assets {
        seen: Vec<(String, f32)>,
        counter: Option<f32>,
    }
    impl Assets {
        fn pack() -> io::Result<Arc<MapParticlePack>> {
            Ok(Arc::new(MapParticlePack {
                camera_hierarchy: None,
                map: 501,
                source_address: "fixture/3~0".into(),
                content_digest: "fixture".into(),
                package: Arc::new(Vec::new()),
                animation: None,
                tree: vec![emitter(0, false, -1)?],
                names: vec![*b"EVA_Plight01\0\0\0\0"],
                visibility_nodes: Vec::new(),
                materials: vec![None],
                diagnostics: Vec::new(),
            }))
        }
    }
    impl EventAssets for Assets {
        fn map_particle_pack(&mut self, _: u32) -> io::Result<Option<Arc<MapParticlePack>>> {
            Self::pack().map(Some)
        }
        fn sample_map_particles(
            &mut self,
            _pack: &MapParticlePack,
            frame: Option<f32>,
            _day: f32,
            objects: &[map_object_animation::Frame],
            _locals: &mut Vec<lycoris_formats::ssf::TransformChannels>,
            _euler: &mut [f32; 3],
        ) -> io::Result<Vec<map_particles::ParticleFrame>> {
            self.counter = frame;
            self.seen = objects
                .iter()
                .map(|object| {
                    let end = object
                        .name
                        .iter()
                        .position(|byte| *byte == 0)
                        .unwrap_or(object.name.len());
                    (
                        String::from_utf8_lossy(&object.name[..end]).into_owned(),
                        object.frame,
                    )
                })
                .collect();
            Ok(Vec::new())
        }
    }
    let mut assets = Assets::default();
    let mut world = World::new(lycoris_core::GameBuild::Debug, PlaybackPolicy::default());
    world.map.displayed = Some(501);
    world.map.object_animation.frames = vec![map_object_animation::Frame {
        node: 4,
        name: *b"EVA_Plight01\0\0\0\0",
        frame: 123.0,
        written_this_run: false,
    }];
    world.run_actors(&mut assets, 1.0)?;
    assert_eq!(assets.seen, vec![("EVA_Plight01".to_owned(), 123.0)]);
    // The stage-1 counter is still passed beside it; the two are separate
    // frames, not one replacing the other.
    assert_eq!(assets.counter, world.map.animation.evaluated_frame());
    Ok(())
}

#[test]
fn scaled_particle_engine_preserves_birth_world_position() -> io::Result<()> {
    let frames = [
        [
            [0.0, 2.0, 0.0, 0.0],
            [-0.5, 0.0, 0.0, 0.0],
            [0.0, 0.0, 1.5, 0.0],
            [10.0, -20.0, 30.0, 1.0],
        ],
        [
            [1.25, 0.25, 0.0, 0.0],
            [0.0, 0.75, 0.125, 0.0],
            [0.0, 0.0, 1.5, 0.0],
            [-70.0, 15.0, 90.0, 1.0],
        ],
    ];
    for engine in frames {
        for origin in [[37.0, -91.0, 640.0], [-3010.0, 700.0, -1800.0]] {
            let mut node = emitter(0, false, -1)?;
            node.parameters.volume = parameters::Volume::Point;
            node.parameters.life = parameters::Life::Never;
            let mut world = ParticleWorld::new(0, 0);
            let id = world.add_tree(&[node])?[0];
            let mut source = math::IDENTITY;
            source[3] = [origin[0], origin[1], origin[2], 1.0];
            world.set_live_frame(id, source, Some(engine));
            assert_eq!(world.emit_now(id, 1, None), 1);
            let mut drawn = Vec::new();
            world.world_sprite_elements(1, &mut drawn);
            assert_eq!(drawn.len(), 1);
            for (actual, expected) in drawn[0].position[..3].iter().zip(origin) {
                assert!(
                    (actual - expected).abs() < 0.002,
                    "scaled engine moved particle birth: {:?} != {origin:?}",
                    drawn[0].position
                );
            }
        }
    }
    Ok(())
}

#[test]
fn particle_inverse_preserves_native_unit_basis_fast_path() {
    let mut near_unit = math::IDENTITY;
    near_unit[0][0] += 0.0000005;
    near_unit[3] = [12.0, -7.0, 20.0, 1.0];
    assert_eq!(math::inverse(&near_unit), math::inverse_rotate(&near_unit));
    let mut scaled = near_unit;
    scaled[0][0] = 1.25;
    assert_ne!(math::inverse(&scaled), math::inverse_rotate(&scaled));
    let source = [31.0, -19.0, 43.0, 1.0];
    let restored = math::transform(math::transform(source, &math::inverse(&scaled)), &scaled);
    for (actual, expected) in restored.into_iter().zip(source) {
        assert!((actual - expected).abs() < 0.00001);
    }
}
