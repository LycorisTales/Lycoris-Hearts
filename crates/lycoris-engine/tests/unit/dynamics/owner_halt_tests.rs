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

/// A fixed root holding a free tip ten units out on a string, with no
/// gravity, drag, rest or motion pull; `owner` is the header's owning object.
fn string_rig(owner: Option<u32>) -> io::Result<Rig> {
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
        root: owner,
    };
    Rig::new(vec![spec], skeleton, None)
}

#[test]
fn held_blend_uses_live_halt_then_promotes_the_pending_byte() -> io::Result<()> {
    let mut rig = string_rig(None)?;
    rig.set_native_halt(8, 8);
    rig.held_update(1., 1, 3.);
    assert_eq!(rig.managers[0].timer, 2.);
    assert_eq!(rig.managers[0].halt_flags_54, 8);
    rig.set_native_halt(0, 8);
    rig.held_update(1., 1, 3.);
    assert_eq!(rig.managers[0].timer, 2.);
    rig.held_update(2., 1, 3.);
    assert_eq!(rig.managers[0].timer, 0.);
    Ok(())
}

/// A hidden owner's manager snaps each joint to its animated world position
/// and keeps the velocity; a shown one carries the tip on its momentum.
#[test]
fn a_hidden_owner_snaps_its_manager_and_keeps_the_velocity() -> io::Result<()> {
    let mut hidden = string_rig(Some(0))?;
    hidden.advance(Tick {
        tick: 1,
        ..Tick::default()
    });
    hidden.store.velocity[1] = [0.0, 6.0, 0.0];
    let mut shown = hidden.clone();
    hidden.advance(Tick {
        tick: 2,
        hidden_managers: 1,
        ..Tick::default()
    });
    shown.advance(Tick {
        tick: 2,
        ..Tick::default()
    });
    assert_eq!(hidden.store.velocity[1], [0.0, 6.0, 0.0]);
    let tip = hidden.skeleton.world_translation(1);
    assert_eq!(hidden.store.position[1], tip);
    assert!(shown.store.position[1][1] > 0.0, "the shown tip moved on");
    Ok(())
}

/// The strong-motion timer counts down around a hidden manager's Run.
#[test]
fn the_strong_timer_still_counts_down_while_hidden() -> io::Result<()> {
    let mut rig = string_rig(Some(0))?;
    rig.advance(Tick {
        tick: 1,
        command_serial: 1,
        strong_frames: 5.0,
        hidden_managers: 1,
        ..Tick::default()
    });
    assert_eq!(rig.managers[0].timer, 4.0);
    Ok(())
}
