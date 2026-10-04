use lycoris_engine::{
    particles::{
        SpriteElement,
        parameters::{EmitterParameters, decode},
    },
    world::{MapParticlePack, ParticleMaterial},
};
use lycoris_formats::fisp::{LoopMode, SpriteRecord};
use lycoris_render::{
    blend::BlendMode,
    particle_draw::{self, BoundsInputs, EMPTY_RADIUS},
    sprites,
};
use std::{io, sync::Arc};

/// Additive ALPHA_1 equation 0x48: A=0, B=2, C=0, D=1.
const ADDITIVE: u64 = 0x48;

fn close(actual: f32, expected: f32, what: &str) {
    assert!(
        (actual - expected).abs() < 1e-3,
        "{what}: {actual} != {expected}"
    );
}

/// A 32x32 sprite record: corners `(-32,-32)..(32,32)` and a full-page UV
/// window, which is what engine A's own `ANIMHEADER_PSIF` holds.
fn record() -> SpriteRecord {
    SpriteRecord {
        p0: [-32.0, -32.0, 0.0, 255.0],
        p1: [32.0, 32.0, 0.0, 0.0],
        st0: [0.0, 0.0, 0.0, 1.0],
        st1: [1.0, 1.0, 0.0, 1.0],
        rgba: [1.0, 1.0, 1.0, 1.0],
    }
}

const PAYLOAD: usize = lycoris_engine::particles::parameters::PAYLOAD_BYTES;

const BLEND_INDEX: usize = 0x2f;
const ADDITIVE_INDEX: u8 = 1;

/// A minimal, valid `SSFPARTICLE`: version 6 and the four bytes these tests
/// vary. Every other mode byte stays zero, which is a decoded default.
fn payload(together: bool, layer: u8, renderer: u8, blend: u8) -> Vec<u8> {
    use lycoris_engine::particles::parameters::{VERSION, offsets};
    let mut payload = vec![0u8; PAYLOAD];
    payload[offsets::VERSION] = VERSION;
    payload[offsets::RENDERER] = renderer;
    payload[offsets::LAYER] = layer;
    payload[offsets::TOGETHER] = u8::from(together);
    payload[BLEND_INDEX] = blend;
    payload[offsets::PARTNER_NODE..][..4].copy_from_slice(&(-1i32).to_le_bytes());

    payload[offsets::LIGHT_ENABLE] = 1;
    payload[offsets::LIGHT_RATE..][..4].copy_from_slice(&0.5f32.to_le_bytes());
    payload
}

fn parameters(together: bool, layer: u8, renderer: u8) -> io::Result<EmitterParameters> {
    let mut notes = Vec::new();
    decode(
        &payload(together, layer, renderer, ADDITIVE_INDEX),
        &mut notes,
    )?
    .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "fixture emitter refused"))
}

fn tree_entry(
    node_index: usize,
    together: bool,
    layer: u8,
    renderer: u8,
) -> io::Result<lycoris_engine::particles::ParticleTreeEmitter> {
    Ok(lycoris_engine::particles::ParticleTreeEmitter {
        node_index,
        camera_frame_flags: 0,
        multipass: Default::default(),
        light_mask: 0,
        parameters: parameters(together, layer, renderer)?,
        sequence: vec![record(); 4],
        loop_mode: LoopMode::Restart,
        mesh: None,
        emitter_matrix: lycoris_engine::particles::math::IDENTITY,
        engine_matrix: lycoris_engine::particles::math::IDENTITY,
        engine_inverse: lycoris_engine::particles::math::IDENTITY,
    })
}

/// One 144-byte FSS node record of type 10, referencing an `LCTP` segment.
fn node(segment_offset: usize) -> Vec<u8> {
    let mut node = vec![0u8; 144];
    node[..2].copy_from_slice(&144u16.to_le_bytes());
    node[4..8].copy_from_slice(&(-1i32).to_le_bytes());
    node[8..12].copy_from_slice(&(segment_offset as u32).to_le_bytes());
    node[15] = 10;
    for offset in [0x30, 0x44, 0x48, 0x4c, 0x60, 0x74, 0x78, 0x7c] {
        node[offset..offset + 4].copy_from_slice(&1f32.to_le_bytes());
    }
    node
}

/// The original package bytes `prepare_pack` re-walks: one `FSS` chain with
/// three `node_type == 10` records, then one `LCTP` segment each.
///
/// It is a real chain, not a stub, because the authored blend index lives
/// **only** in those `LCTP` payloads — `EmitterParameters` does not decode
/// `+0x2F` and `ParticleMaterial` does not keep it.
fn package(layer: u8, renderers: [u8; 3], blends: [u8; 3]) -> (Vec<u8>, [usize; 3]) {
    let body = 4 + 4 + 4 + 4 + 3 * 144 + 4;
    let scene = 16 + body;
    let emitter = 16 + PAYLOAD;
    let offsets = [scene, scene + emitter, scene + 2 * emitter];
    let mut bytes = b"FSS\0".to_vec();
    for value in [body as u32, 0, scene as u32, 2, 0, 3, 3] {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    for offset in offsets {
        bytes.extend_from_slice(&node(offset));
    }
    bytes.extend_from_slice(&1u32.to_le_bytes());
    for (index, offset) in offsets.iter().enumerate() {
        let next = if index == 2 { 0 } else { emitter };
        bytes.extend_from_slice(b"LCTP");
        for value in [PAYLOAD as u32, (*offset) as u32, next as u32] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.extend_from_slice(&payload(index == 1, layer, renderers[index], blends[index]));
    }
    (bytes, offsets)
}

fn material() -> ParticleMaterial {
    ParticleMaterial {
        fis_offset: 743_552,
        csa: 0,
        tex0: [0, 0],
        alpha: vec![ADDITIVE],
        sequences: vec![vec![record(); 4]],
    }
}

/// Nodes 37/38/39 with the middle one *together*, which is the map-6
/// fireplace's own shape: three emitters, two engines, and the together
/// emitter's owner later in FSS node order.
fn pack(layer: u8) -> io::Result<Arc<MapParticlePack>> {
    pack_with(layer, [3, 3, 3], [ADDITIVE_INDEX; 3], [true, false, true])
}

fn pack_with(
    layer: u8,
    renderers: [u8; 3],
    blends: [u8; 3],
    materials: [bool; 3],
) -> io::Result<Arc<MapParticlePack>> {
    let (bytes, _) = package(layer, renderers, blends);
    Ok(Arc::new(MapParticlePack {
        camera_hierarchy: None,
        map: 6,
        source_address: "fixture/3~0".into(),
        content_digest: "fixture".into(),
        package: Arc::new(bytes),
        animation: None,
        names: vec![[0u8; 16]; 3],
        visibility_nodes: Vec::new(),
        tree: vec![
            tree_entry(37, false, layer, renderers[0])?,
            tree_entry(38, true, layer, renderers[1])?,
            tree_entry(39, false, layer, renderers[2])?,
        ],
        materials: materials
            .iter()
            .map(|present| present.then(material))
            .collect(),
        diagnostics: Vec::new(),
    }))
}

fn element(engine: usize, slot: usize, position: [f32; 4], quad: [f32; 4]) -> SpriteElement {
    let source = record();
    SpriteElement {
        engine,
        slot,
        layer: 1,
        position,
        previous: position,
        previous_colour: [255.0, 136.0, 9.0, 128.0],
        quad,
        colour: [255.0, 136.0, 9.0, 128.0],
        element_colour: [255.0, 136.0, 9.0, 128.0],
        record: 0,
        corners: source.corners(),
        uvs: source.uvs(),
    }
}

#[test]
fn one_draw_per_engine_and_none_for_a_together_emitter() -> io::Result<()> {
    let pack = pack(1)?;
    let prepared = particle_draw::prepare_pack(&pack)?;
    assert!(prepared.entries[0].is_some());
    assert!(
        prepared.entries[1].is_none(),
        "a together emitter owns no engine and submits no chain"
    );
    assert!(prepared.entries[2].is_some());
    // `session::map_particles` publishes a binding per engine-owning emitter;
    // the together emitter contributes none.
    let bindings = [(0usize, 0usize), (1, 2)];
    let sprites = vec![
        element(0, 0, [1.0, 2.0, 3.0, 1.0], [0.0, 1.0, 1.0, 0.0]),
        element(0, 1, [1.0, 4.0, 3.0, 1.0], [0.0, 1.0, 1.0, 0.0]),
        element(1, 0, [8.0, 2.0, 3.0, 1.0], [0.0, 1.0, 1.0, 0.0]),
    ];
    let mut notes = Vec::new();
    let draws = particle_draw::map_draws(&pack, &prepared, &bindings, &sprites, 0, &mut notes)?;
    assert_eq!(draws.len(), 2);
    assert_eq!(draws[0].node_index, 37);
    assert_eq!(draws[1].node_index, 39);
    assert_eq!(draws[0].elements.len(), 2);
    assert_eq!(draws[1].elements.len(), 1);
    assert_eq!(draws[0].bucket, sprites::PARTICLE_BUCKET);
    assert_eq!(draws[0].blend, BlendMode::Add);
    assert!(draws[0].textured);
    assert_eq!(draws[0].image.map(|image| image.fis_offset), Some(743_552));
    assert!(notes.is_empty(), "{notes:?}");

    assert_eq!(particle_draw::blend_mode(0)?, BlendMode::Opaque);
    assert_eq!(particle_draw::blend_mode(1)?, BlendMode::Add);
    assert_eq!(particle_draw::blend_mode(2)?, BlendMode::Alpha);
    assert_eq!(particle_draw::blend_mode(3)?, BlendMode::Subtract);
    for unnamed in [4u8, 5, 6, 7, 8, 9, 10, 11] {
        assert!(particle_draw::blend_mode(unnamed).is_err(), "{unnamed}");
    }
    Ok(())
}

#[test]
fn an_engine_with_no_binding_is_counted_and_named_not_drawn() -> io::Result<()> {
    let pack = pack(1)?;
    let prepared = particle_draw::prepare_pack(&pack)?;

    let sprites = vec![
        element(0, 0, [1.0, 2.0, 3.0, 1.0], [0.0, 1.0, 1.0, 0.0]),
        element(7, 0, [1.0, 2.0, 3.0, 1.0], [0.0, 1.0, 1.0, 0.0]),
    ];
    let mut notes = Vec::new();
    let draws = particle_draw::map_draws(&pack, &prepared, &[(0, 0)], &sprites, 0, &mut notes)?;
    assert_eq!(draws.len(), 1);
    assert_eq!(draws[0].elements.len(), 1);
    assert_eq!(notes.len(), 1);
    assert!(notes[0].contains("particles.unbound-engines"), "{notes:?}");
    assert!(
        notes[0].contains("engines with no published material owner"),
        "{notes:?}"
    );
    Ok(())
}

#[test]
fn an_unmeasured_layer_refuses_its_engine_by_name() -> io::Result<()> {
    assert_eq!(sprites::bucket(0)?, 1);
    assert_eq!(sprites::bucket(1)?, 5);
    assert_eq!(sprites::bucket(2)?, 2);
    assert_eq!(sprites::bucket(3)?, 3);
    let pack = pack(4)?;
    let prepared = particle_draw::prepare_pack(&pack)?;
    assert!(prepared.entries.iter().all(Option::is_none));
    assert_eq!(
        prepared
            .notes
            .iter()
            .filter(|note| note.contains("particles.layer-unowned"))
            .count(),
        2
    );
    let mut notes = Vec::new();
    let draws = particle_draw::map_draws(
        &pack,
        &prepared,
        &[(0, 0), (1, 2)],
        &[element(0, 0, [0.0; 4], [0.0, 1.0, 1.0, 0.0])],
        0,
        &mut notes,
    )?;
    assert!(draws.is_empty());
    Ok(())
}

#[test]
fn a_node_whose_renderer_has_no_material_draws_nothing_and_says_so() -> io::Result<()> {
    let pack = pack_with(1, [5, 3, 3], [ADDITIVE_INDEX; 3], [false, false, true])?;
    let prepared = particle_draw::prepare_pack(&pack)?;
    assert!(prepared.entries[0].is_none());
    assert!(
        prepared
            .notes
            .iter()
            .any(|note| note.contains("particles.renderer-unowned")
                && note.contains("has no material")),
        "{:?}",
        prepared.notes
    );

    let sibling = prepared.entries[2]
        .as_ref()
        .ok_or_else(|| io::Error::other("an unowned renderer took its sibling's draw"))?;
    assert_eq!(sibling.node_index, 39);
    assert!(sibling.textured);
    assert!(sibling.image.is_some());
    Ok(())
}

#[test]
fn a_point_draws_its_pool_colour_without_a_texture_or_sprite_record() -> io::Result<()> {
    let mut pack = pack_with(1, [0, 3, 3], [ADDITIVE_INDEX; 3], [false, false, true])?;
    Arc::make_mut(&mut pack).tree[0].sequence.clear();
    let prepared = particle_draw::prepare_pack(&pack)?;
    let entry = prepared.entries[0]
        .as_ref()
        .ok_or_else(|| io::Error::other("POINT has no draw consumer"))?;
    assert_eq!(entry.shape, particle_draw::ElementShape::Point);
    assert_eq!(entry.blend, BlendMode::Add);
    assert!(!entry.textured);
    assert!(entry.image.is_none());
    let mut point = element(0, 0, [10.0, 20.0, 30.0, 1.0], [100.0; 4]);
    point.record = 999; // POINT never dereferences a FISP record.
    point.element_colour = [10.0, 20.0, 30.0, 64.0];
    point.colour = [255.0; 4];
    let draws =
        particle_draw::map_draws(&pack, &prepared, &[(0, 0)], &[point], 0, &mut Vec::new())?;
    assert_eq!(draws[0].elements[0].colour, point.element_colour);
    assert_eq!(draws[0].elements[0].record_rgba, [1.0; 4]);
    assert_eq!(
        draws[0].elements[0]
            .quad_for(entry.shape, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0])
            .corners,
        [[10.0, 20.0, 30.0]; 4]
    );
    assert!(
        prepared.entries[2]
            .as_ref()
            .is_some_and(|entry| entry.textured)
    );
    Ok(())
}

#[test]
fn a_broad_line_uses_native_width_and_historical_colour_without_a_texture() -> io::Result<()> {
    let mut pack = pack_with(1, [2, 3, 3], [ADDITIVE_INDEX; 3], [false, false, true])?;
    let node = &mut Arc::make_mut(&mut pack).tree[0];
    node.sequence.clear();
    node.parameters.connection = 2;
    node.parameters.width = 2.0;
    node.parameters.extend_line = 1.0;
    node.parameters.tail_alpha_step = 64.0;
    let prepared = particle_draw::prepare_pack(&pack)?;
    let entry = prepared.entries[0]
        .as_ref()
        .ok_or_else(|| io::Error::other("broad line has no draw consumer"))?;
    assert!(!entry.textured);
    assert!(entry.image.is_none());
    assert!(matches!(
        entry.shape,
        particle_draw::ElementShape::BroadLine {
            vertices: 2,
            width: 2.0,
            ..
        }
    ));
    let mut head = element(0, 0, [10.0, 20.0, 30.0, 1.0], [100.0; 4]);
    head.previous = [10.0, 15.0, 30.0, 1.0];
    head.element_colour = [123.0, 100.0, 50.0, 120.0];
    head.previous_colour = [80.0, 70.0, 60.0, 100.0];
    let draws = particle_draw::map_draws(&pack, &prepared, &[(0, 0)], &[head], 0, &mut Vec::new())?;
    let quad = draws[0].elements[0].quad_for(entry.shape, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    assert_eq!(
        quad.corners,
        [
            [12.0, 20.0, 30.0],
            [8.0, 20.0, 30.0],
            [12.0, 15.0, 30.0],
            [8.0, 15.0, 30.0]
        ]
    );
    assert_eq!(quad.colours[..2], [head.element_colour; 2]);
    assert_eq!(quad.colours[2..], [[80.0, 70.0, 60.0, 36.0]; 2]);
    Ok(())
}

#[test]
#[ignore = "requires original USA game source through LYCORIS_GAME_PATH"]
fn playtest3_source_point_and_broadline_nodes_reach_real_draw_consumers() -> io::Result<()> {
    use lycoris_engine::{particles::ParticleWorld, world::EventAssets};
    use lycoris_session_assets::SourceAssets;
    let path = std::env::var_os("LYCORIS_GAME_PATH")
        .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?;
    let (mut assets, build, _) = SourceAssets::open(std::path::Path::new(&path))?;
    assert_eq!(build, lycoris_core::GameBuild::Usa);
    for (map, source, nodes) in [
        (400, "606/3~0", vec![(101, 0), (102, 2), (103, 2)]),
        (402, "608/3~0", vec![(40, 0), (41, 2)]),
        (409, "615/3~0", vec![(48, 0), (49, 2), (52, 2)]),
        (423, "629/3~0", vec![(13, 0), (14, 2)]),
    ] {
        let pack = assets
            .map_particle_pack(map)?
            .ok_or_else(|| io::Error::other("source particle pack missing"))?;
        assert_eq!(pack.source_address, source);
        let prepared = particle_draw::prepare_pack(&pack)?;
        let mut world = ParticleWorld::new(11, 12);
        let emitters = world.add_tree(&pack.tree)?;
        let mut bindings = Vec::new();
        for &(node_index, renderer) in &nodes {
            let slot = pack
                .tree
                .iter()
                .position(|node| node.node_index == node_index)
                .ok_or_else(|| io::Error::other("source particle node missing"))?;
            let node = &pack.tree[slot];
            assert_eq!(node.parameters.renderer, renderer);
            assert_eq!(node.parameters.kind, if renderer == 0 { 1 } else { 4 });
            assert_eq!(
                node.parameters.connection,
                if renderer == 0 { 3 } else { 2 }
            );
            assert!(node.sequence.is_empty());
            assert!(pack.materials[slot].is_none());
            let entry = prepared.entries[slot]
                .as_ref()
                .ok_or_else(|| io::Error::other("source primitive still has no consumer"))?;
            assert!(!entry.textured && entry.image.is_none());
            assert!(if renderer == 0 {
                entry.shape == particle_draw::ElementShape::Point
            } else {
                matches!(
                    entry.shape,
                    particle_draw::ElementShape::BroadLine { vertices: 2, .. }
                )
            });
            assert!(world.emit_now(emitters[slot], 1, None) > 0);
            bindings.push((world.emitters[emitters[slot]].engine, slot));
        }
        world.tick(1.0 / 60.0);
        let mut sprites = Vec::new();
        world.world_sprite_elements(10_000, &mut sprites);
        let rng = world.random().parts();
        let draws = particle_draw::map_draws_of(
            &pack,
            &prepared,
            &bindings,
            &sprites,
            0,
            &mut Vec::new(),
            false,
        )?;
        assert_eq!(
            world.random().parts(),
            rng,
            "draw preparation consumed simulation RNG"
        );
        for &(node, renderer) in &nodes {
            let draw = draws
                .iter()
                .find(|draw| draw.node_index as usize == node)
                .ok_or_else(|| io::Error::other("source node produced no draw"))?;
            assert!(!draw.elements.is_empty());
            if renderer == 0 {
                assert!(draw.elements.len() >= 3);
            } else {
                assert!(draw.elements.iter().all(|element| element.tail.is_some()));
            }
            eprintln!(
                "PLAYTEST3PARTICLE map={map} node={node} renderer={renderer} entries={} blend={:?}",
                draw.elements.len(),
                draw.blend
            );
        }
    }
    Ok(())
}

#[test]
fn a_record_index_outside_the_sequence_is_refused_not_clamped() -> io::Result<()> {
    let pack = pack(1)?;
    let prepared = particle_draw::prepare_pack(&pack)?;
    let mut stray = element(0, 0, [0.0; 4], [0.0, 1.0, 1.0, 0.0]);
    stray.record = 9;
    let mut notes = Vec::new();
    let error = particle_draw::map_draws(&pack, &prepared, &[(0, 0)], &[stray], 0, &mut notes)
        .err()
        .ok_or_else(|| io::Error::other("a stray sprite record was admitted"))?;
    assert!(
        error.to_string().contains("sprite record 9 is outside its"),
        "{error}"
    );
    Ok(())
}

#[test]
fn the_bounds_branch_is_the_engine_s_and_an_empty_engine_resets_to_ten_thousand() {
    let inputs = BoundsInputs::authored(45.254833, 10.0);
    let sphere = particle_draw::engine_sphere([-1.0, -2.0, -3.0], [3.0, 6.0, 9.0], 4, inputs);
    close(sphere.center[0], 1.0, "centre x");
    close(sphere.center[1], 2.0, "centre y");
    close(sphere.center[2], 3.0, "centre z");
    // extent (2, 4, 6) + splat(0 + 10) = (12, 14, 16); |.| + AA0.
    let expected = (12.0f32 * 12.0 + 14.0 * 14.0 + 16.0 * 16.0).sqrt() + 45.254833;
    close(sphere.radius, expected, "radius");

    let empty = particle_draw::engine_sphere(
        [f32::INFINITY; 3],
        [f32::NEG_INFINITY; 3],
        0,
        BoundsInputs::authored(45.254833, 10.0),
    );
    assert_eq!(empty.center, [0.0; 3]);
    assert_eq!(empty.radius, EMPTY_RADIUS);
}

#[test]
fn the_quad_helper_agrees_with_the_record_form_it_replaces() {
    // `SpriteElement` publishes the record's own corners, UVs and the already
    // modulated colour; building from them must give exactly what building from
    // the record and the raw element colour gives.
    let source = record();
    let element_colour = [255.0, 136.0, 9.0, 128.0];
    let position = [4.178939, -61.45916, 3.23887];
    let rotation = [0.05286423, 0.8393891, 0.9033555];
    let (right, up) = ([0.0, 0.0, 1.0], [0.0, 1.0, 0.0]);
    let from_record = sprites::quad(position, rotation, element_colour, &source, right, up);
    let from_published = sprites::quad_from_record(
        position,
        rotation,
        // `min(record.rgba * element.colour, 255)`, already applied.
        std::array::from_fn(|lane| (element_colour[lane] * source.rgba[lane]).min(255.0)),
        source.corners(),
        source.uvs(),
        right,
        up,
    );
    assert_eq!(from_record, from_published);
}

#[test]
fn a_console_live_element_expands_to_its_own_rotated_quad() {
    let source = record();
    let centre = [328.8481, -115.1994, 217.6915];
    let quad = sprites::quad_from_record(
        centre,
        [0.05286423, 0.8393891, 0.9033555],
        [135.8791, 24.73298, 0.0, 35.52549],
        source.corners(),
        source.uvs(),
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
    );
    // Corner 0 is `(-32, -32)` scaled by `(Sx, Sy)` then rotated by
    // `R = [[cos, sin], [-sin, cos]]`.
    let (theta, sx, sy) = (0.05286423f32, 0.8393891f32, 0.9033555f32);
    let (sin, cos) = (theta.sin(), theta.cos());
    let (cx, cy) = (-32.0 * sx, -32.0 * sy);
    close(
        quad.corners[0][0],
        centre[0] + cos * cx + sin * cy,
        "corner 0 x",
    );
    close(
        quad.corners[0][1],
        centre[1] - sin * cx + cos * cy,
        "corner 0 y",
    );
    close(quad.corners[0][2], centre[2], "corner 0 z");
    // The strip's third corner shares x0 and takes y1: `(x0,y0)(x1,y0)(x0,y1)`.
    let (cx, cy) = (-32.0 * sx, 32.0 * sy);
    close(
        quad.corners[2][0],
        centre[0] + cos * cx + sin * cy,
        "corner 2 x",
    );
    // A full-page window, in the record's own normalised `ST`.
    assert_eq!(quad.uvs[0], [0.0, 0.0]);
    assert_eq!(quad.uvs[3], [1.0, 1.0]);
    // The record's RGBA is 1.0 on every lane here, so the element colour stands
    // and is *not* multiplied twice.
    close(quad.colours[0][0], 135.8791, "red");
    close(quad.colours[0][3], 35.52549, "alpha");
}

#[test]
fn the_camera_billboard_axes_are_the_view_rows_and_the_two_conventions_are_transposes() {
    // A camera yawed 45 degrees: right and forward both mix world x and z.
    let root = std::f32::consts::FRAC_1_SQRT_2;
    let view = [
        [root, 0.0, -root, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [root, 0.0, root, 0.0],
        [10.0, 20.0, 30.0, 1.0],
    ];
    let (right, up) = particle_draw::camera_billboard_axes(&view);
    close(right[0], root, "right x");
    close(right[1], 0.0, "right y");
    close(right[2], -root, "right z");
    assert_eq!(up, [0.0, 1.0, 0.0]);
    // The other convention's answer for the same matrix, which is what the
    // scene pass used to take: still orthonormal, and still not the camera's
    // plane. `right` picks up a world-z lane the camera's right axis has the
    // opposite sign of.
    let (wrong_right, wrong_up) = sprites::billboard_axes(&view);
    assert_ne!(wrong_right, right);
    assert_eq!(wrong_up, [0.0, 1.0, 0.0]);
    close(wrong_right[2], root, "transposed right z");
    // Both are unit length, which is exactly why the defect never produced a
    // stretched or degenerate quad, only a foreshortened one.
    for axis in [right, up, wrong_right, wrong_up] {
        let length = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
        close(length, 1.0, "unit axis");
    }
    // The measurable consequence: the quad's projected width. Against the
    // camera's own forward direction (view row 2) the correct `right` has no
    // component, while the transposed one does — that component is the part of
    // the sprite that disappears into the screen.
    let forward = [view[2][0], view[2][1], view[2][2]];
    let along = |a: [f32; 3]| a[0] * forward[0] + a[1] * forward[1] + a[2] * forward[2];
    close(along(right), 0.0, "correct right is in the screen plane");
    assert!(
        along(wrong_right).abs() > 0.9,
        "the transposed right is nearly along the view direction: {}",
        along(wrong_right)
    );
}

const LAMP_AMBIENT: [f32; 4] = [0.325_49, 0.403_922, 0.725_49, 1.0];
const LAMP_LIGHT_RATE: f32 = 0.5;
/// One live pool element of that engine, `pool+0x20`.
const LAMP_ELEMENT: [f32; 4] = [200.000_02, 237.555_88, 48.000_004, 56.319_98];

fn shading(
    lit: bool,
    colours: [[f32; 4]; 4],
    ambient: [f32; 4],
    base: [f32; 4],
) -> particle_draw::EngineShading {
    particle_draw::EngineShading {
        lit,
        light_rate: LAMP_LIGHT_RATE,
        colours,
        ambient,
        base_colour: base,
    }
}

#[test]
fn the_lit_colour_rate_is_recalccolorrate_over_the_engine_s_own_lightstate() {
    let rate = particle_draw::colour_rate(shading(
        true,
        [[0.0; 4]; 4],
        LAMP_AMBIENT,
        [1.0, 1.0, 1.0, 1.0],
    ))
    .unwrap_or_else(|| {
        unreachable!(
            "a lit engine always multiplies: RecalcColorRate clears VU 14 lane x at slot 0x314"
        )
    });
    // Every light colour row is zero for this object, so `(C0+C1+C2+C3)*0.5`
    // contributes nothing and the rate is the ambient. The `w` lane is VU 13's,
    // which `SQ.xyz` at slot 0x316 leaves as the base colour's alpha.
    close(rate[0], LAMP_AMBIENT[0], "rate red");
    close(rate[1], LAMP_AMBIENT[1], "rate green");
    close(rate[2], LAMP_AMBIENT[2], "rate blue");
    close(rate[3], 1.0, "rate alpha is VU 13 w, not the summed one");

    // A row that is not zero is summed and scaled, and the ambient is added
    // last through `MADDw` — the same order the vertex kernel uses.
    let lit = particle_draw::colour_rate(shading(
        true,
        [
            [0.20, 0.10, 0.05, 0.0],
            [0.02, 0.04, 0.06, 0.0],
            [0.0; 4],
            [0.0; 4],
        ],
        LAMP_AMBIENT,
        [1.0, 1.0, 1.0, 0.5],
    ))
    .unwrap_or_else(|| unreachable!("lit"));
    close(lit[0], (0.20 + 0.02) * 0.5 + LAMP_AMBIENT[0], "summed red");
    close(
        lit[1],
        (0.10 + 0.04) * 0.5 + LAMP_AMBIENT[1],
        "summed green",
    );
    close(lit[2], (0.05 + 0.06) * 0.5 + LAMP_AMBIENT[2], "summed blue");
    close(lit[3], 0.5, "the w lane is the base colour's alpha");
}

#[test]
fn an_unlit_engine_multiplies_only_when_its_base_colour_is_not_white() {
    assert_eq!(
        particle_draw::colour_rate(shading(
            false,
            [[0.0; 4]; 4],
            LAMP_AMBIENT,
            [1.0, 1.0, 1.0, 1.0],
        )),
        None,
        "base colour (1,1,1,1) sets VU 14 lane x and _$Vu1ParticleShader returns at slot 0x2A7"
    );
    let faded = particle_draw::colour_rate(shading(
        false,
        [[0.0; 4]; 4],
        LAMP_AMBIENT,
        [0.5, 0.5, 0.5, 1.0],
    ))
    .unwrap_or_else(|| unreachable!("a non-white base colour clears VU 14 lane x"));
    assert_eq!(faded, [0.5, 0.5, 0.5, 1.0]);
    assert_eq!(
        particle_draw::colour_rate(particle_draw::EngineShading::unlit_white()),
        None,
        "a scene with no light manager scales nothing"
    );
}

#[test]
fn the_colour_rate_clamp_sits_between_the_two_multiplies() -> io::Result<()> {
    let pack = pack(1)?;
    let prepared = particle_draw::prepare_pack(&pack)?;
    let bindings = [(0usize, 0usize)];
    let mut sprites = vec![element(0, 0, [0.0; 4], [0.0, 1.0, 1.0, 0.0])];
    sprites[0].element_colour = [200.0, 200.0, 200.0, 200.0];
    sprites[0].colour = [100.0, 100.0, 100.0, 100.0];
    let mut notes = Vec::new();
    let mut draws = particle_draw::map_draws(&pack, &prepared, &bindings, &sprites, 0, &mut notes)?;
    // The pack's record RGBA is (1,1,1,1); halve it so the two orders differ.
    for element in &mut draws[0].elements {
        element.record_rgba = [0.5, 0.5, 0.5, 0.5];
    }
    draws[0].apply_colour_rate(Some([2.0, 2.0, 2.0, 2.0]));
    for lane in 0..4 {
        // clamp(200 * 2, 0, 255) * 0.5 = 127.5, not (200 * 0.5) * 2 = 200.
        close(
            draws[0].elements[0].colour[lane],
            127.5,
            "clamped then modulated",
        );
    }
    Ok(())
}

/// The identity: no rate leaves every published colour byte where it was, so a
/// scene with no light manager and an unlit white engine draw exactly what they
/// drew before this rule existed.
#[test]
fn no_rate_and_a_unit_rate_leave_every_element_colour_alone() -> io::Result<()> {
    let pack = pack(1)?;
    let prepared = particle_draw::prepare_pack(&pack)?;
    let bindings = [(0usize, 0usize)];
    let sprites = vec![element(0, 0, [0.0; 4], [0.0, 1.0, 1.0, 0.0])];
    let mut notes = Vec::new();
    let mut draws = particle_draw::map_draws(&pack, &prepared, &bindings, &sprites, 0, &mut notes)?;
    let published = draws[0].elements[0].colour;
    draws[0].apply_colour_rate(None);
    assert_eq!(draws[0].elements[0].colour, published);
    draws[0].apply_colour_rate(Some([1.0; 4]));
    assert_eq!(draws[0].elements[0].colour, published);
    Ok(())
}

/// The pack carries the two authored words onto every engine draw, so the
/// consumer that owns the light manager needs nothing else, and the drawn
/// colour is the console's.
#[test]
fn an_engine_draw_carries_ssfparticle_0x2e_and_0x58_and_reproduces_the_lamp() -> io::Result<()> {
    let pack = pack(1)?;
    let prepared = particle_draw::prepare_pack(&pack)?;
    let bindings = [(0usize, 0usize)];
    let mut sprites = vec![element(0, 0, [0.0; 4], [0.0, 1.0, 1.0, 0.0])];
    sprites[0].element_colour = LAMP_ELEMENT;
    sprites[0].colour = LAMP_ELEMENT;
    let mut notes = Vec::new();
    let mut draws = particle_draw::map_draws(&pack, &prepared, &bindings, &sprites, 0, &mut notes)?;
    assert!(draws[0].lit, "SSFPARTICLE+0x2E reaches the draw");
    close(draws[0].light_rate, LAMP_LIGHT_RATE, "SSFPARTICLE+0x58");
    assert_eq!(draws[0].colour_rate, None, "nothing applied yet");

    let rate = particle_draw::colour_rate(particle_draw::EngineShading {
        lit: draws[0].lit,
        light_rate: draws[0].light_rate,
        colours: [[0.0; 4]; 4],
        ambient: LAMP_AMBIENT,
        base_colour: [1.0; 4],
    });
    draws[0].apply_colour_rate(rate);
    let colour = draws[0].elements[0].colour;
    // The drawn RGBAQ must retain the red/green ratio. Applying MODULATE to unclamped bright vertex
    // colours would saturate both channels.
    close(colour[0], 65.098, "red");
    close(colour[1], 95.954, "green");
    close(colour[2], 34.823, "blue");
    close(
        colour[3],
        56.320,
        "alpha is scaled by VU 13's w, which is 1.0 here",
    );
    assert!(
        colour[0] / colour[1] < 0.70,
        "the console's disc is green, not yellow: R/G {}",
        colour[0] / colour[1]
    );
    Ok(())
}

fn line_payload(renderer: u8, connection: u8, width: f32, extend: f32, tail_alpha: f32) -> Vec<u8> {
    use lycoris_engine::particles::parameters::offsets;
    let mut bytes = payload(false, 1, renderer, ADDITIVE_INDEX);
    bytes[offsets::CONNECTION] = connection;
    bytes[offsets::WIDTH..][..4].copy_from_slice(&width.to_le_bytes());
    bytes[offsets::EXTEND_LINE..][..4].copy_from_slice(&extend.to_le_bytes());
    bytes[offsets::TAIL_ALPHA_STEP..][..4].copy_from_slice(&tail_alpha.to_le_bytes());
    bytes
}

/// A one-node pack whose only emitter authors the stretched renderer.
fn line_pack(
    renderer: u8,
    connection: u8,
    width: f32,
    extend: f32,
    tail_alpha: f32,
) -> io::Result<Arc<MapParticlePack>> {
    let bytes = line_payload(renderer, connection, width, extend, tail_alpha);
    let mut notes = Vec::new();
    let parameters = decode(&bytes, &mut notes)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "fixture emitter refused"))?;
    let (package_bytes, _) = package(1, [renderer; 3], [ADDITIVE_INDEX; 3]);
    let mut tree = tree_entry(37, false, 1, renderer)?;
    tree.parameters = parameters;
    Ok(Arc::new(MapParticlePack {
        camera_hierarchy: None,
        map: 6,
        source_address: "fixture/3~0".into(),
        content_digest: "fixture".into(),
        package: Arc::new(package_bytes),
        animation: None,
        names: vec![[0u8; 16]],
        visibility_nodes: Vec::new(),
        tree: vec![tree],
        materials: vec![Some(material())],
        diagnostics: Vec::new(),
    }))
}

#[test]
fn renderer_4_is_the_spriteline_microprogram_and_names_its_program() {
    use lycoris_engine::particles::parameters::Renderer;

    for (mode, program, name) in [
        (0u8, 3u8, "vu1_dotparticle_renderer"),
        (1, 4, "vu1_lineparticle_renderer"),
        (2, 5, "vu1_broadlineparticle_renderer"),
        (3, 6, "vu1_spriteparticle_renderer"),
        (4, 7, "vu1_spritelineparticle_renderer"),
        (5, 8, "vu1_filterspriteparticle_renderer"),
        (6, 9, "vu1_3dspriteparticle_renderer"),
    ] {
        let renderer = match Renderer::from_byte(mode) {
            Some(renderer) => renderer,
            None => panic!("mode {mode} is one of MakeTag's seven arms"),
        };
        assert_eq!(renderer.vu1_program(), program);
        assert_eq!(renderer.microprogram(), name);
    }

    assert!(Renderer::from_byte(7).is_none());
    assert!(Renderer::from_byte(255).is_none());
    assert!(Renderer::from_byte(4).is_some_and(Renderer::is_stretched));
    assert!(!Renderer::from_byte(3).is_some_and(Renderer::is_stretched));
}

#[test]
fn a_two_vertex_renderer_4_element_draws_a_streak_along_its_own_motion() -> io::Result<()> {
    let pack = line_pack(4, 2, 8.0, 18.0, 0.0)?;
    let prepared = particle_draw::prepare_pack(&pack)?;
    let entry = prepared.entries[0]
        .as_ref()
        .ok_or_else(|| io::Error::other("the stretched renderer lost its draw"))?;
    assert_eq!(
        entry.shape,
        particle_draw::ElementShape::Line {
            vertices: 2,
            extend_line: 18.0,
            width: 8.0,
            tail_alpha_step: 0.0,
        }
    );

    assert_eq!(entry.bounds.width, Some(8.0));

    // One element that moved one unit along +x in the last Run.
    let mut sprite = element(0, 0, [100.0, 0.0, 0.0, 1.0], [0.0, 1.0, 1.0, 0.0]);
    sprite.previous = [99.0, 0.0, 0.0, 1.0];
    let mut notes = Vec::new();
    let draws = particle_draw::map_draws(&pack, &prepared, &[(0, 0)], &[sprite], 0, &mut notes)?;
    let draw = &draws[0];

    let tail = draw.elements[0]
        .tail
        .ok_or_else(|| io::Error::other("a Line shape published no tail vertex"))?;
    close(tail[0], 82.0, "extended tail x");

    // The camera looks down -z with x right and y up, so the segment lies
    // along the billboard's own x and the +/-width offset is on y.
    let (right, up) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    let quad = draw.elements[0].quad_for(draw.shape, right, up);
    // 0x188..0x18B: corner A = (p.x + h.y, p.y - h.x), corner B the negation,
    // with h = normalize(tangent) * width = (8, 0).
    close(quad.corners[0][0], 100.0, "head corner A x");
    close(quad.corners[0][1], -8.0, "head corner A y");
    close(quad.corners[1][1], 8.0, "head corner B y");
    close(quad.corners[2][0], 82.0, "tail corner A x");
    close(quad.corners[2][1], -8.0, "tail corner A y");
    close(quad.corners[3][1], 8.0, "tail corner B y");
    // The sprite quad this replaces is the record's own 64x64 disc about the
    // element point; the streak is 18 units long and 16 wide instead.
    let disc = draw.elements[0].quad(right, up);
    close(disc.corners[0][0], 68.0, "the sprite quad it replaces");
    Ok(())
}

#[test]
fn a_streak_pointing_at_the_camera_has_no_width() -> io::Result<()> {
    // `MOVE.z vf16, vf0` (VU slot 0x143) zeroes the tangent's depth lane before
    // it is normalised, so an element whose motion is straight along the view
    // axis has no perpendicular and its quad is degenerate. That is why the
    // console's bursts are hollow in the middle rather than filled.
    let pack = line_pack(4, 2, 8.0, 18.0, 0.0)?;
    let prepared = particle_draw::prepare_pack(&pack)?;
    let mut sprite = element(0, 0, [0.0, 0.0, 100.0, 1.0], [0.0, 1.0, 1.0, 0.0]);
    sprite.previous = [0.0, 0.0, 99.0, 1.0];
    let mut notes = Vec::new();
    let draws = particle_draw::map_draws(&pack, &prepared, &[(0, 0)], &[sprite], 0, &mut notes)?;
    let quad = draws[0].elements[0].quad_for(draws[0].shape, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    for corner in [0usize, 1] {
        close(
            quad.corners[corner][0],
            0.0,
            "no width across the view axis",
        );
        close(
            quad.corners[corner][1],
            0.0,
            "no width across the view axis",
        );
    }
    Ok(())
}

#[test]
fn a_spriteline_node_with_one_stream_vertex_is_named_and_drawn_as_a_sprite() -> io::Result<()> {
    let pack = line_pack(4, 1, 8.0, 18.0, 0.0)?;
    let prepared = particle_draw::prepare_pack(&pack)?;
    let entry = prepared.entries[0]
        .as_ref()
        .ok_or_else(|| io::Error::other("the node lost its draw"))?;
    assert_eq!(entry.shape, particle_draw::ElementShape::Sprite);
    assert!(
        prepared
            .notes
            .iter()
            .any(|note| note.contains("particles.line-without-tail")),
        "{:?}",
        prepared.notes
    );
    Ok(())
}

#[test]
fn a_stretched_node_preserves_previous_rgb_and_clamps_tail_alpha_before_shading() -> io::Result<()>
{
    let pack = line_pack(4, 2, 8.0, 18.0, 32.0)?;
    let prepared = particle_draw::prepare_pack(&pack)?;
    let mut sprite = element(0, 0, [100.0, 0.0, 0.0, 1.0], [0.0, 1.0, 1.0, 0.0]);
    sprite.previous = [99.0, 0.0, 0.0, 1.0];
    sprite.previous_colour = [40.0, 80.0, 120.0, 18.0];
    let mut notes = Vec::new();
    let mut draws =
        particle_draw::map_draws(&pack, &prepared, &[(0, 0)], &[sprite], 0, &mut notes)?;
    let element = &draws[0].elements[0];
    assert_eq!(element.tail_element_colour, Some([40.0, 80.0, 120.0, 0.0]));
    assert_eq!(element.tail_colour, Some([40.0, 80.0, 120.0, 0.0]));
    let quad = element.quad_for(draws[0].shape, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    assert_eq!(quad.colours[0], element.colour);
    assert_eq!(quad.colours[1], element.colour);
    assert_eq!(quad.colours[2], [40.0, 80.0, 120.0, 0.0]);
    assert_eq!(quad.colours[3], [40.0, 80.0, 120.0, 0.0]);

    draws[0].apply_colour_rate(Some([2.0, 0.5, 1.0, 0.5]));
    assert_eq!(
        draws[0].elements[0].tail_colour,
        Some([80.0, 40.0, 120.0, 0.0]),
        "the historical tail is shaded after its own alpha decrement"
    );
    assert!(
        !prepared
            .notes
            .iter()
            .any(|note| note.contains("particles.line-tail-alpha")),
        "the implemented law is no longer a refusal: {:?}",
        prepared.notes
    );
    Ok(())
}

#[test]
fn renderer_6_selects_the_camera_independent_3d_sprite_program() -> io::Result<()> {
    let pack = line_pack(6, 1, 1.0, 1.0, 0.0)?;
    let prepared = particle_draw::prepare_pack(&pack)?;
    assert_eq!(
        prepared.entries[0]
            .as_ref()
            .ok_or_else(|| io::Error::other("renderer 6 lost its draw"))?
            .shape,
        particle_draw::ElementShape::Sprite3D
    );
    assert!(
        !prepared
            .notes
            .iter()
            .any(|note| note.contains("particles.renderer-3dsprite")),
        "the implemented program is no longer a fallback: {:?}",
        prepared.notes
    );
    let mut sprite = element(0, 0, [10.0, 20.0, 30.0, 1.0], [0.0, 0.0, 2.0, 0.0]);
    sprite.quad = [std::f32::consts::FRAC_PI_2, 0.0, 2.0, 0.0];
    let mut notes = Vec::new();
    let draws = particle_draw::map_draws(&pack, &prepared, &[(0, 0)], &[sprite], 0, &mut notes)?;
    let element = &draws[0].elements[0];
    let a = element.quad_for(draws[0].shape, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    let b = element.quad_for(draws[0].shape, [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
    assert_eq!(
        a.corners, b.corners,
        "program 9 reads no camera billboard axes"
    );
    Ok(())
}

#[test]
fn camera_posture_follow_engine_publication_moves_existing_particle_draw_and_replays()
-> io::Result<()> {
    use lycoris_assets::transform::{CONSTRUCTED_OBJECT_FLAGS, ScaleFlagMode, compose_node};
    use lycoris_engine::particles::{ParticleWorld, frame, math};
    use lycoris_formats::ssf::TransformChannels;
    let pack = line_pack(3, 1, 1.0, 1.0, 0.0)?;
    let prepared = particle_draw::prepare_pack(&pack)?;
    let mut p = pack.tree[0].parameters.clone();
    p.follow_node = true;
    p.pool_size = 2;
    p.scale[0] = 1.0;
    p.colour = [255.0, 136.0, 9.0, 128.0];
    let mut particles = ParticleWorld::new(1, 2);
    let emitter = particles.add_emitter(p, vec![record(); 4], LoopMode::Restart)?;
    let engine = particles.emitters[emitter].engine;
    let mut local = TransformChannels {
        position: [3.0, 4.0, 5.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
    };
    let pivot = TransformChannels {
        position: [0.0; 3],
        ..local
    };
    let matrix = |local| -> io::Result<_> {
        Ok(math::transpose(
            &compose_node(
                local,
                pivot,
                None,
                CONSTRUCTED_OBJECT_FLAGS,
                ScaleFlagMode::ForceInherit,
            )?
            .world,
        ))
    };
    frame::apply(
        &mut local,
        0x380,
        Some(frame::CameraFrame {
            position: [0.0; 3],
            euler: [0.2, -0.4, 0.3],
        }),
    )?;
    let first_matrix = matrix(local)?;
    particles.set_live_frame(emitter, first_matrix, Some(first_matrix));
    assert_eq!(particles.emit_now(emitter, 1, Some([10.0, 20.0, 30.0])), 1);
    let mut local_sprites = Vec::new();
    particles.sprite_elements(4, &mut local_sprites);
    assert_eq!(local_sprites.len(), 1);
    let stored_position = local_sprites[0].position;
    let draw = |particles: &ParticleWorld| -> io::Result<_> {
        let mut sprites = Vec::new();
        particles.world_sprite_elements(4, &mut sprites);
        let mut notes = Vec::new();
        let draws =
            particle_draw::map_draws(&pack, &prepared, &[(engine, 0)], &sprites, 0, &mut notes)?;
        assert!(notes.is_empty(), "{notes:?}");
        Ok(draws)
    };
    let first = draw(&particles)?;
    for (actual, expected) in first[0].elements[0]
        .centre
        .into_iter()
        .zip([10.0, 20.0, 30.0])
    {
        close(actual, expected, "birth world centre");
    }
    let saved = particles.clone();
    let saved_local = local;
    frame::apply(
        &mut local,
        0x380,
        Some(frame::CameraFrame {
            position: [0.0; 3],
            euler: [-0.1, 0.6, -0.2],
        }),
    )?;
    let second_matrix = matrix(local)?;
    particles.set_live_frame(emitter, second_matrix, Some(second_matrix));
    let second = draw(&particles)?;
    let expected = math::transform(stored_position, &second_matrix);
    assert_eq!(
        second[0].elements[0].centre,
        [expected[0], expected[1], expected[2]]
    );
    assert_ne!(first[0].elements[0].centre, second[0].elements[0].centre);
    let a = first[0].elements[0].quad([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    let b = second[0].elements[0].quad([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    for corner in 0..4 {
        for lane in 0..3 {
            close(
                b.corners[corner][lane] - a.corners[corner][lane],
                second[0].elements[0].centre[lane] - first[0].elements[0].centre[lane],
                "retained draw vertex displacement",
            );
        }
    }
    let digest = |draws: &[particle_draw::EngineDraw]| {
        particle_draw::draw_digest([("camera-frame-pack", draws)])
    };
    assert_ne!(digest(&first), digest(&second));
    particles = saved;
    local = saved_local;
    assert_eq!(digest(&draw(&particles)?), digest(&first));
    frame::apply(
        &mut local,
        0x380,
        Some(frame::CameraFrame {
            position: [0.0; 3],
            euler: [-0.1, 0.6, -0.2],
        }),
    )?;
    let replay_matrix = matrix(local)?;
    particles.set_live_frame(emitter, replay_matrix, Some(replay_matrix));
    assert_eq!(digest(&draw(&particles)?), digest(&second));
    Ok(())
}
