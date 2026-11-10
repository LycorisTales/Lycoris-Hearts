use super::*;
fn identity() -> Matrix {
    [
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ]
}
fn fixture() -> State {
    let data = rta::Node {
        offset: 0,
        child_offset: 0,
        bound_object: 0,
        broad_channel: 128,
        volume_channel: 128,
        sibling_flags: 32,
        reserved_b: 0,
        name_index: 0,
        volume_index: 0,
        sphere: [0., 0., 0., 10.],
    };
    let pack = Pack {
        map: 1,
        nodes: vec![Node {
            data,
            name: [0; 16],
            object: Some(0),
            children: vec![],
        }],
        volumes: vec![rta::Volume {
            offset: 0,
            extent: [1.; 3],
            tag: [32, 0, 0, 0],
            centre: [0.; 4],
        }],
        descendants: vec![vec![0, 1], vec![1]],
        auto_rate: Default::default(),
        palette: Default::default(),
        palette_tree_offset: 0,
        waves: Default::default(),
        projectors: Vec::new(),
        project_boxes: Vec::new(),
        multipass_sizes_log2: Vec::new(),
    };
    let mut state = State::default();
    state.attach(Arc::new(pack));
    state.config = Some(Config {
        target: Target::Camera,
        index: 2,
        offset: [0.; 3],
        duration: 0.,
        radius: 1.,
        flags: 0x02000000,
    });
    state
}
/// WhereIsHeroMain: only channel-0x40 nodes answer, the first hit in
/// array order wins, and `atoi` reads the name from byte 6.
#[test]
fn where_is_hero_reads_the_first_channel_40_area_name() {
    let node = |channel: u8, name: &[u8]| Node {
        data: rta::Node {
            offset: 0,
            child_offset: 0,
            bound_object: 0,
            broad_channel: channel,
            volume_channel: channel,
            sibling_flags: 32,
            reserved_b: 0,
            name_index: 0,
            volume_index: 0,
            sphere: [0., 0., 0., 10.],
        },
        name: {
            let mut out = [0u8; 16];
            out[..name.len()].copy_from_slice(name);
            out
        },
        object: Some(0),
        children: vec![],
    };
    let pack = Pack {
        map: 1,
        nodes: vec![
            node(0x80, b"disp_000999"),
            node(0x40, b"area0_1003"),
            node(0x40, b"area0_1004"),
            node(0x40, b"area0_0312"),
        ],
        volumes: vec![rta::Volume {
            offset: 0,
            extent: [5.; 3],
            tag: [32, 0, 0, 0],
            centre: [0.; 4],
        }],
        descendants: vec![vec![0]],
        auto_rate: Default::default(),
        palette: Default::default(),
        palette_tree_offset: 0,
        waves: Default::default(),
        projectors: Vec::new(),
        project_boxes: Vec::new(),
        multipass_sizes_log2: Vec::new(),
    };
    let mut far = identity();
    far[0][3] = 500.;
    let worlds = vec![
        Some(identity()),
        Some(identity()),
        Some(identity()),
        Some(far),
    ];
    assert_eq!(where_is(&pack, [0.; 3], &worlds), Some(1003));
    assert_eq!(where_is(&pack, [470., 0., 0.], &worlds), Some(312));
    assert_eq!(where_is(&pack, [200., 0., 0.], &worlds), None);
    assert_eq!(atoi(b" -42x"), -42);
    assert_eq!(atoi(b"abc"), 0);
}
#[test]
fn running_fade_finishes_before_retarget_and_clone_resumes_identically() {
    let mut state = fixture();
    state.config.as_mut().unwrap().duration = 4.;
    state.run(Some(identity()), &[Some(identity())], 1.);
    let mut restored = state.clone();
    let mut outside = identity();
    outside[0][3] = 30.;

    for alpha in [0.75, 0.5, 0.25, 0., 0., 0., 0.25, 0.5, 0.75, 1., 1.] {
        state.run(Some(outside), &[Some(identity())], 1.);
        restored.run(Some(outside), &[Some(identity())], 1.);
        assert_eq!(state, restored);
        let expected = if alpha == 1. {
            Vec::new()
        } else {
            vec![(0, alpha), (1, alpha)]
        };
        assert_eq!(state.alphas(), expected);
    }
    assert!(state.alphas().is_empty());
    assert!(
        state
            .rates
            .iter()
            .all(|rate| !rate.transparency_is_working(2))
    );
}

/// 0x1502 bit0 (camera cut): the next capture replays a running fade at 0
/// frames and clears the bit (USA 271314..27133C).
#[test]
fn instant_bit_snaps_a_running_fade_once() {
    let mut state = fixture();
    state.config.as_mut().unwrap().duration = 4.;
    state.run(Some(identity()), &[Some(identity())], 1.);
    let mut outside = identity();
    outside[0][3] = 30.;
    state.instant = true;
    state.run(Some(outside), &[Some(identity())], 1.);
    assert!(!state.instant);
    assert!(state.alphas().is_empty());
}

#[test]
fn background_palette_morph_reads_and_writes_every_record_with_the_id() {
    use crate::animation_texture_modifier::{TextureModifierOwner, TextureModifierValue};
    let owner = |record_offset: usize, id: u32, start: f32| TextureModifierOwner {
        mesh: crate::animation_colour::ColourObjectId {
            tree_offset: 0,
            node: 0,
        },
        segment_offset: 64,
        record_offset,
        slot: 1,
        id,
        name: [0; 2],
        value: TextureModifierValue::Palette {
            parameter_bits: start.to_bits(),
            variant: 0,
        },
        scroll_record: None,
    };
    let mut palette = crate::animation_texture_modifier::TextureModifierLayout::default();
    palette.owners = vec![
        owner(0x10, 3, 0.25),
        owner(0x40, 3, 0.75),
        owner(0x70, 4, 0.5),
    ];
    let pack = Pack {
        map: 1,
        nodes: Vec::new(),
        volumes: Vec::new(),
        descendants: vec![vec![0]],
        auto_rate: Default::default(),
        palette,
        palette_tree_offset: 0,
        waves: Default::default(),
        projectors: Vec::new(),
        project_boxes: Vec::new(),
        multipass_sizes_log2: Vec::new(),
    };
    let mut state = State::default();
    state.attach(Arc::new(pack));
    // GetPaletteMorphValue: the first record with the id; -1 when none.
    assert_eq!(state.palette_value(0, 3), 0.25);
    assert_eq!(state.palette_value(0, 9), -1.0);
    assert!(state.palette_rows().is_empty());
    assert!(state.rates[0].play_palette_morph(0, 3, 0.0, Some(0.25), 1.0));
    state.run(None, &[], 1.0);
    // SetPaletteMorphValue: both id-3 records, never id 4.
    let rows = state.palette_rows();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.id == 3 && row.value == 1.0));
}

/// CFlareCoverageInvestigator +0x420/+0x424/+0x42C (Run 1D93F0) in a saved
/// state: the rows survive encode/decode, ride on the restored boundary's
/// presentation, and the next Run's CreateTree pass drops them.
#[test]
fn saved_lens_flare_coverage_rides_the_restored_boundary_only() {
    let id = crate::animation_colour::ColourObjectId {
        tree_offset: 0x40,
        node: 3,
    };
    let flare = crate::lens_flare::LensFlarePresentation {
        id,
        definition: Arc::new(lycoris_formats::lens_flare::LensFlare {
            colour: 0x00FF_FFFF,
            intensity: 1.0,
            flag_23c: false,
            screen_wash: false,
            elements: Vec::new(),
        }),
        streaks: Arc::from([]),
        coverage: None,
    };
    let mut state = State {
        lens_flares: Some(Arc::from([flare])),
        ..State::default()
    };
    let row = crate::lens_flare::FlareCoverage {
        id,
        window: [0, 92],
        // 64 of the 256 stored words were nearer: 64 * 0x3B800000.
        coverage: 0.25,
        tick: 7,
        actor_slot: None,
    };
    let other = crate::lens_flare::FlareCoverage {
        id: crate::animation_colour::ColourObjectId {
            tree_offset: 0x40,
            node: 4,
        },
        ..row
    };
    // A character's row with the same node belongs to its model, not the map.
    let character = crate::lens_flare::FlareCoverage {
        actor_slot: Some(2),
        ..row
    };
    state.set_lens_flare_coverage(vec![row, other, character]);
    assert_eq!(state.lens_flare_coverage, vec![row]);

    let bytes = crate::snapshot::encode(&state).unwrap();
    let mut loaded: State = crate::snapshot::decode(&bytes, None).unwrap();
    assert_eq!(loaded.lens_flare_rows()[0].coverage, Some(row));

    loaded.create_lens_flares(&mut crate::rng::EngineRandom::from_seed(1));
    assert!(loaded.lens_flare_coverage.is_empty());
    assert_eq!(loaded.lens_flare_rows()[0].coverage, None);
}
