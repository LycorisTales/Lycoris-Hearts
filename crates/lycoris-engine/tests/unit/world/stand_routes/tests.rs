use super::*;

#[test]
fn literal_zero_does_not_query_a_stand() -> io::Result<()> {
    let point = PointOperand {
        x: 0,
        y: 0,
        z: 0,
        ..Default::default()
    };
    let resolved = resolve_route_point(&point, |_| panic!("literal point queried stand"))?;
    assert_eq!(resolved, RoutePointResolution::Literal([0.0; 3]));
    Ok(())
}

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

#[test]
fn missing_stand_has_native_zero_branch() -> io::Result<()> {
    let point = PointOperand {
        x: 1002,
        stand_code: true,
        ..Default::default()
    };
    let resolved = resolve_route_point(&point, |code| {
        assert_eq!(code, 1002);
        Ok(StandLookup::NativeMissing)
    })?;
    assert_eq!(resolved, RoutePointResolution::MissingStand { code: 1002 });
    assert_eq!(resolved.position(), [0.0; 3]);
    Ok(())
}
