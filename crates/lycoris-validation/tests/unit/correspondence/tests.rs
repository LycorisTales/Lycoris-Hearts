use super::*;

#[test]
fn the_inspection_transform_matches_the_app() -> io::Result<()> {
    // The two numbers `lycoris-app/src/inspection_camera.rs` pins in its own
    // test, recomputed here so a change there fails this file.
    let camera = inspection_camera(
        "reference",
        InspectionCamera {
            yaw: 0.0,
            pitch: 0.0,
            zoom: 1.0,
        },
        [10.0, 20.0, 30.0],
        2.0,
        1280,
        720,
    )?;
    let view = transform_point(&camera.view, [10.0, 22.0, 30.0]);
    for (value, expected) in view.iter().zip([0.0, -1.0, 0.0, 1.0]) {
        assert!((value - expected).abs() < 1e-12, "{view:?}");
    }
    let clip = transform_point(&camera.world_to_clip(), [10.0, 20.0, 30.0]);
    for (value, expected) in clip.iter().zip([0.0, 0.0, 0.5, 1.0]) {
        assert!((value - expected).abs() < 1e-12, "{clip:?}");
    }
    // World +Y is down the picture at zero pitch: the game's Y points down.
    let above = project(&camera, "above", [10.0, 22.0, 30.0]);
    let centre = project(&camera, "centre", [10.0, 20.0, 30.0]);
    assert!(above.pixel[1] > centre.pixel[1]);
    assert!(
        inspection_camera("bad", InspectionCamera::default(), [0.0; 3], 0.0, 1280, 720).is_err()
    );
    Ok(())
}
