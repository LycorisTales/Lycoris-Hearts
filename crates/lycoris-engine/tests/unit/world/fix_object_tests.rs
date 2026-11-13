use super::*;
use crate::commands::actor_semantics::ActorRef;

const NODE: FixNode = FixNode::Node {
    index: 3,
    name: *b"kura\0\0\0\0\0\0\0\0\0\0\0\0",
};

fn setup(operation: CaptureOperation) -> CaptureSetup {
    CaptureSetup {
        actor: ActorRef {
            index: 0,
            number: 2083,
            variant: 0,
        },
        index: 0,
        node: NodeName::None,
        offset: Vector3::new(15.0, 0.0, 0.0),
        offset_flag: true,
        posture: None,
        posture_flag: false,
        extra_flag: false,
        operation,
    }
}

fn translation(x: f32, y: f32, z: f32) -> Matrix {
    let mut matrix = IDENTITY;
    matrix[0][3] = x;
    matrix[1][3] = y;
    matrix[2][3] = z;
    matrix
}

/// Script command 0x3A connects with a life flag byte 5 bit 7 never counts
/// down; the character update takes the captured point into the parent frame.
#[test]
fn connected_capture_writes_the_parent_local_point() -> io::Result<()> {
    let mut object = FixObject::default();
    let connect = setup(CaptureOperation::Connect {
        target: (7, 0),
        name: NodeName::None,
    });
    let bound = Some((NODE, [1.0, 2.0, 3.0], IDENTITY_QUATERNION));
    assert_eq!(object.command(bound, &connect)?, None);
    assert_eq!(object.capture.flags_04, 0xFC);
    assert!(object.capture(Some(translation(10.0, 20.0, 30.0)), 1.0, &mut |_| Ok(None))?);
    assert_eq!(object.capture.life_0c, 1.0);
    let (position, rotation) = local_from_capture(
        object.capture.position_10,
        object.capture.posture_30,
        Some(translation(5.0, 0.0, 0.0)),
    );
    assert_eq!(position, [20.0, 20.0, 30.0]);
    assert_eq!(rotation, IDENTITY_QUATERNION);
    Ok(())
}

/// The release's own object is bound before the release, so the restore
/// writes back the locals it has just read.
#[test]
fn release_restores_the_object_it_just_bound() -> io::Result<()> {
    let mut object = FixObject::default();
    let connect = setup(CaptureOperation::Connect {
        target: (7, 0),
        name: NodeName::None,
    });
    object.command(Some((NODE, [1.0, 2.0, 3.0], IDENTITY_QUATERNION)), &connect)?;
    let release = setup(CaptureOperation::Release { restore_node: true });
    let bound = Some((NODE, [4.0, 5.0, 6.0], IDENTITY_QUATERNION));
    assert_eq!(object.command(bound, &release)?, bound);
    assert_eq!(object.node, None);
    assert!(!object.capture(Some(IDENTITY), 1.0, &mut |_| Ok(None))?);
    Ok(())
}
