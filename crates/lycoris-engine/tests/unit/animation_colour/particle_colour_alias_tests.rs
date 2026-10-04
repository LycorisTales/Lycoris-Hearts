use super::*;
use crate::particles::{ParticleTreeEmitter, math, parameters};
use lycoris_formats::fisp::LoopMode;

fn emitter(node_index: usize, together: bool, partner: i32) -> io::Result<ParticleTreeEmitter> {
    let mut payload = vec![0; parameters::PAYLOAD_BYTES];
    payload[parameters::offsets::VERSION] = parameters::VERSION;
    payload[parameters::offsets::POOL_SIZE..parameters::offsets::POOL_SIZE + 4]
        .copy_from_slice(&4u32.to_le_bytes());
    payload[parameters::offsets::TOGETHER] = u8::from(together);
    payload[parameters::offsets::PARTNER_NODE..parameters::offsets::PARTNER_NODE + 4]
        .copy_from_slice(&partner.to_le_bytes());
    let parameters = parameters::decode(&payload, &mut Vec::new())?
        .ok_or_else(|| io::Error::other("synthetic emitter refused"))?;
    Ok(ParticleTreeEmitter {
        node_index,
        camera_frame_flags: 0,
        multipass: Default::default(),
        light_mask: 0,
        parameters,
        sequence: Vec::new(),
        loop_mode: LoopMode::from_byte(0),
        mesh: None,
        emitter_matrix: math::IDENTITY,
        engine_matrix: math::IDENTITY,
        engine_inverse: math::IDENTITY,
    })
}
#[test]
fn together_emitter_writes_partner_engine_and_restores() -> io::Result<()> {
    let nodes = (0..2)
        .map(|node| {
            let mut name = [0; 16];
            name[..4].copy_from_slice(if node == 0 { b"join" } else { b"host" });
            let object = ColourObjectId {
                tree_offset: 0,
                node,
            };
            ColourModelNode {
                source_node_type: 1,
                source_group_shadow_volume: false,
                render_flags: 0,
                name_hash: native_name_hash(&name),
                name,
                object,
                destination: ColourDestination::ParticleEngine(object),
            }
        })
        .collect();
    let mut state = ModelColourState::new(Arc::new(ColourModelLayout { nodes }))?;
    let track = ColourControllerTrack {
        name: state.layout.nodes[0].name,
        name_hash: 0,
        lookup_name: true,
        channels: vec![ControllerChannel {
            type_id: 42,
            selector: 0,
            axis: 0,
            per_object_flag: 0,
            parameter_kind: 0,
            key_count: 1,
            parameter: Vec::new(),
        }],
    };
    state.bind_tracks(&[track], false);
    let write = ColourWrite {
        track: 0,
        channel: 0,
        value: [1.0, 1.0, 1.0, 0.25],
        lanes: 8,
    };
    let before = state.clone();
    assert_eq!(
        state.apply_writes(&[write], false),
        Err("particle-engine colour binding unavailable")
    );
    assert_eq!(state, before);
    let tree = [emitter(0, true, 1)?, emitter(1, false, -1)?];
    state.bind_particle_tree(&tree).unwrap();
    assert_eq!(
        state.particle_targets.as_ref().unwrap(),
        &vec![Some(1), Some(1)]
    );
    state.apply_writes(&[write], false).unwrap();
    assert_eq!(state.values.renderers()[0], RendererColour::default());
    assert_eq!(
        state.colour_value_for_node(0).unwrap(),
        [1.0, 1.0, 1.0, 0.25]
    );
    assert_eq!(
        state.colour_value_for_node(1).unwrap(),
        [1.0, 1.0, 1.0, 0.25]
    );
    let saved = state.clone();
    state
        .apply_writes(
            &[ColourWrite {
                value: [1.0, 1.0, 1.0, 0.75],
                ..write
            }],
            false,
        )
        .unwrap();
    assert_eq!(saved.colour_value_for_node(1).unwrap()[3], 0.25);
    assert!(
        state
            .write_colour_value_for_node(0, [0.2, 0.3, 0.4, 0.5])
            .unwrap()
    );
    assert_eq!(
        state.colour_value_for_node(1).unwrap(),
        [0.2, 0.3, 0.4, 0.5]
    );
    state.particle_targets = Some(vec![None, Some(1)]);
    assert_eq!(state.renderer_node_binding(0), Ok(None));
    let before = state.values.clone();
    state.apply_writes(&[write], false).unwrap();
    assert_eq!(state.values, before);
    assert!(!state.write_colour_value_for_node(0, [0.9; 4]).unwrap());
    assert_eq!(state.values, before);
    Ok(())
}
