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
fn collision_fade_restores_parent_and_children_when_camera_leaves() {
    let mut state = fixture();
    let mut camera = identity();
    camera[0][3] = 2.;
    state.run(Some(camera), &[Some(identity())], 1.);
    assert_eq!(state.alphas(), vec![(0, 0.), (1, 0.)]);
    camera[0][3] = 2.01;
    state.run(Some(camera), &[Some(identity())], 1.);
    assert!(state.alphas().is_empty());
    camera[0][3] = 0.;
    state.run(Some(camera), &[Some(identity())], 1.);
    state.reset();
    assert!(state.alphas().is_empty());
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
#[test]
fn disabled_volume_does_not_hide_and_force_visible_restores() {
    let mut state = fixture();
    Arc::make_mut(state.pack.as_mut().unwrap()).volumes[0].tag[0] |= 16;
    state.run(Some(identity()), &[Some(identity())], 1.);
    assert!(state.alphas().is_empty());
    Arc::make_mut(state.pack.as_mut().unwrap()).volumes[0].tag[0] &= !16;
    state.run(Some(identity()), &[Some(identity())], 1.);
    assert_eq!(state.alphas().len(), 2);
    state.force_visible = true;
    state.run(Some(identity()), &[Some(identity())], 1.);
    assert!(state.alphas().is_empty());
}
