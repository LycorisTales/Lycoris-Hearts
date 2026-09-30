use super::*;

fn row() -> LiveLightRate {
    LiveLightRate {
        name: "WLD_TL01".into(),
        clock: LightAnimationClock::DayFrame,
        frame: 0.0,
        intensity: Some(0.25),
        colour: None,
        colour_lanes: [None; 3],
        refusals: Vec::new(),
    }
}

#[test]
fn scalar_and_vector_light_writes_follow_control_order() {
    let mut vector_then_scalar = row();
    write_light_colour_vector(&mut vector_then_scalar, [0.1, 0.2, 0.3]);
    write_light_colour_lane(&mut vector_then_scalar, 1, 0.0);
    assert_eq!(vector_then_scalar.colour, Some([0.1, 0.2, 0.3]));
    assert_eq!(vector_then_scalar.colour_lanes, [None, Some(0.0), None]);
    assert_eq!(vector_then_scalar.intensity, Some(0.25));

    let mut scalar_then_vector = row();
    write_light_colour_lane(&mut scalar_then_vector, 1, 0.0);
    write_light_colour_vector(&mut scalar_then_vector, [0.4, 0.5, 0.6]);
    assert_eq!(scalar_then_vector.colour, Some([0.4, 0.5, 0.6]));
    assert_eq!(scalar_then_vector.colour_lanes, [None; 3]);
    assert_eq!(scalar_then_vector.intensity, Some(0.25));
}
