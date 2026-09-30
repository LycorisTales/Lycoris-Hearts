use super::*;

#[test]
fn linear_cycle_preserves_terminal_time_0021ea90() -> Result<(), Refusal> {
    let identity = [0., 0., 0., 1.];
    let peak = [0.2, 0., 0., 0.9797959];
    let keys = Keys::Quaternion(vec![
        QuaternionKey {
            time: 0.,
            tangent_in: 0.,
            tangent_out: 0.,
            unknown_0c: 0,
            value: identity,
        },
        QuaternionKey {
            time: 50.,
            tangent_in: 0.,
            tangent_out: 0.,
            unknown_0c: 0,
            value: peak,
        },
        QuaternionKey {
            time: 100.,
            tangent_in: 0.,
            tangent_out: 0.,
            unknown_0c: 0,
            value: peak,
        },
    ]);
    let Keys::Quaternion(points) = &keys else {
        unreachable!()
    };
    for frame in [75., 175., 4775., -25.] {
        let placement = place(&keys, WrapMode::Cycle, WrapMode::Cycle, frame)?;
        let actual =
            sample_quaternion_keys(points, false, WrapMode::Cycle, WrapMode::Cycle, placement)?;
        assert_eq!(actual, fast_slerp(peak, identity, 0.5));
    }
    for frame in [99.999, 100., 100.001] {
        let placement = place(&keys, WrapMode::Cycle, WrapMode::Cycle, frame)?;
        let actual =
            sample_quaternion_keys(points, false, WrapMode::Cycle, WrapMode::Cycle, placement)?;
        assert!(
            actual[0].abs() < 0.00001,
            "cycle seam at {frame}: {actual:?}"
        );
    }
    Ok(())
}
