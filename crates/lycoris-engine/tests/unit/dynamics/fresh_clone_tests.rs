use super::tables::{JointSpec, LinkSpec};
use super::*;

fn node_at(position: [f32; 3]) -> NodeChannels {
    NodeChannels {
        position,
        rotation: [0., 0., 0., 1.],
        scale: [1.; 3],
        pivot: IDENTITY,
        runtime_root: false,
    }
}

/// A fixed root holding a free tip ten units out on a string; no gravity,
/// drag, rest or motion pull, so only inertia moves the tip.
fn string_rig() -> io::Result<Rig> {
    let nodes = [node_at([0.; 3]), node_at([10., 0., 0.])];
    let mut skeleton = Skeleton::new(&nodes, &[None, Some(0)], IDENTITY)?;
    skeleton.begin_input(IDENTITY);
    skeleton.commit_input();
    let joint = |node, fixed, link_count| JointSpec {
        node,
        constraint: None,
        mass: 1.0,
        radius: 2.0,
        motion_rate: 60.0,
        drag: 0.0,
        rest_rate: 0.0,
        fixed,
        flags: 0,
        link_count,
    };
    let spec = ManagerSpec {
        node: 0,
        blend: 0.0,
        force: [0.; 3],
        joints: vec![joint(0, true, 1), joint(1, false, 0)],
        links: vec![LinkSpec {
            source: 0,
            target: 1,
            stiffness: 1.0,
            radius: 2.0,
            trim_start: 0.0,
            trim_end: 0.0,
            kind: 0,
            flags: 0,
            offset: [0.; 3],
            scale: [0.; 3],
        }],
        collisions: Vec::new(),
        constraints: Vec::new(),
        ik_after_collision: false,
        root: None,
    };
    Rig::new(vec![spec], skeleton, None)
}

/// A quarter turn about +Y.
const TURNED: Matrix = [
    [0., 0., 1., 0.],
    [0., 1., 0., 0.],
    [-1., 0., 0., 0.],
    [0., 0., 0., 1.],
];

/// Steps tick 1 at rest, then tick 2 with the root turned a quarter, after
/// `input` has fed the tick's input.
fn turned_rig(input: impl FnOnce(&mut Skeleton)) -> io::Result<(Rig, [f32; 4])> {
    let mut rig = string_rig()?;
    rig.advance(Tick {
        tick: 1,
        ..Tick::default()
    });
    let settled = rig.skeleton().node_rotation(0);
    let skeleton = rig.skeleton_mut();
    skeleton.begin_input(TURNED);
    input(skeleton);
    skeleton.commit_input();
    rig.advance(Tick {
        tick: 2,
        root: TURNED,
        ..Tick::default()
    });
    Ok((rig, settled))
}

#[test]
fn a_clone_after_the_step_takes_the_joints_before_it() -> io::Result<()> {
    let (rig, settled) = turned_rig(|_| {})?;
    assert_ne!(rig.skeleton().node_rotation(0), settled, "the root turned");
    let clone = rig.fresh_clone_at_root(IDENTITY, 2)?;
    assert_eq!(clone.skeleton().node_rotation(0), settled);
    assert_eq!(clone.store.rest[0], settled);
    assert_eq!(clone.store.last[0], settled);
    assert_eq!(clone.store.motion[0], settled);
    Ok(())
}

#[test]
fn a_clone_takes_the_tick_input_on_driven_joints() -> io::Result<()> {
    let input = [0., 0.382_683_43, 0., 0.923_879_5];
    let (rig, _) = turned_rig(|skeleton| skeleton.input_rotation(0, input))?;
    let clone = rig.fresh_clone_at_root(IDENTITY, 2)?;
    assert_eq!(clone.skeleton().node_rotation(0), input);
    assert_eq!(clone.store.rest[0], input);
    Ok(())
}

#[test]
fn a_clone_before_the_step_takes_the_live_joints() -> io::Result<()> {
    let (rig, _) = turned_rig(|_| {})?;
    let clone = rig.fresh_clone_at_root(IDENTITY, 3)?;
    assert_eq!(
        clone.skeleton().node_rotation(0),
        rig.skeleton().node_rotation(0)
    );
    Ok(())
}
