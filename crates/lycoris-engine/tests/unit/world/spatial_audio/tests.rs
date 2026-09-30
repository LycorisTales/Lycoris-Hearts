use super::*;
#[test]
fn spatial_inverse_square_and_speaker_sector() -> io::Result<()> {
    let near = stereo_volume(1, [0.0, 0.0, 1500.0], 500.0, 1000.0)?;
    let far = stereo_volume(1, [0.0, 0.0, 10500.0], 500.0, 1000.0)?;
    assert_eq!((near.left, near.right), (11584, 11584));
    assert_eq!((far.left, far.right), (115, 115));
    let left = stereo_volume(2, [-707.1068, 0.0, 1207.1068], 500.0, 1000.0)?;
    assert!(left.right.abs() < 2);
    assert!(left.left.abs() > 16380);
    Ok(())
}
