use super::*;

#[test]
fn flagged_point_uses_unsigned_code_and_authored_coordinates() -> io::Result<()> {
    let point = PointOperand {
        x: -1,
        y: 900,
        z: 901,
        stand_code: true,
        ..Default::default()
    };
    let resolved = resolve_route_point(&point, |code| {
        assert_eq!(code, 65535);
        Ok(StandLookup::Pose(StandPose {
            authored: [125.5, -20.25, 334.75],
            rotation: [1.0; 3],
            empty: false,
        }))
    })?;
    assert_eq!(resolved.position(), [125.5, -20.25, 334.75]);
    assert!(matches!(
        resolved,
        RoutePointResolution::Stand { code: 65535, .. }
    ));
    Ok(())
}
