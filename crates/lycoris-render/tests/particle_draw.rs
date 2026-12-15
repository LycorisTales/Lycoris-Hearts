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
    particle_draw::{self},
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
/// window, which is what engine A's own animation header holds.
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

/// A minimal, valid particle record: version 6 and the four bytes these tests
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
        specified_camera: false,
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
        package: Arc::from(bytes),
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
    assert_eq!(particle_draw::blend_mode(4)?, BlendMode::DestinationAdd);
    for unnamed in [5u8, 6, 7, 8, 9, 10, 11] {
        assert!(particle_draw::blend_mode(unnamed).is_err(), "{unnamed}");
    }
    Ok(())
}

#[test]
fn a_captured_live_element_expands_to_its_own_rotated_quad() {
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
    // The other convention's answer for the same matrix: still orthonormal, and
    // still not the camera's plane. `right` picks up a world-z lane the
    // camera's right axis has the opposite sign of.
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
    // contributes nothing and the rate is the ambient. The `w` lane stays the
    // base colour's alpha, which the `SQ.xyz` store leaves in place.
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
        package: Arc::from(package_bytes),
        animation: None,
        names: vec![[0u8; 16]],
        visibility_nodes: Vec::new(),
        tree: vec![tree],
        materials: vec![Some(material())],
        diagnostics: Vec::new(),
    }))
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

/// The particle attribute setter stores the blend index itself for an engine
/// with no element, the transparency test keeps its default bucket while that
/// byte is zero, and the renderer's first chunk masks depth only for a non-zero
/// index.
#[test]
fn an_unblended_point_engine_takes_the_default_bucket_and_writes_depth() -> io::Result<()> {
    let pack = pack_with(1, [0, 0, 0], [0, 0, ADDITIVE_INDEX], [false; 3])?;
    let prepared = particle_draw::prepare_pack(&pack)?;
    let opaque = prepared.entries[0]
        .as_ref()
        .ok_or_else(|| io::Error::other("the unblended point engine lost its draw"))?;
    assert_eq!(opaque.blend, BlendMode::Opaque);
    assert_eq!(opaque.bucket, 0);
    assert_eq!(opaque.zmsk, Some(false));
    let sprites = [element(0, 0, [0., 0., 3., 1.], [0., 1., 1., 0.])];
    let mut draws =
        particle_draw::map_draws(&pack, &prepared, &[(0, 0)], &sprites, 0, &mut Vec::new())?;
    draws[0].set_programmable_colour_rate([1., 1., 1., 0.5]);
    assert_eq!((draws[0].bucket, draws[0].zmsk), (2, Some(true)));
    // A new picture starts with the authored state after the fade clears.
    let restored =
        particle_draw::map_draws(&pack, &prepared, &[(0, 0)], &sprites, 0, &mut Vec::new())?;
    assert_eq!((restored[0].bucket, restored[0].zmsk), (0, Some(false)));
    let blended = prepared.entries[2]
        .as_ref()
        .ok_or_else(|| io::Error::other("the additive point engine lost its draw"))?;
    assert_eq!(blended.blend, BlendMode::Add);
    assert_eq!(blended.bucket, sprites::PARTICLE_BUCKET);
    assert_eq!(blended.zmsk, Some(true));
    Ok(())
}
