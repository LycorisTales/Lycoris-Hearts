use super::ScenePose;

#[test]
fn camera_alpha_multiplies_existing_node_alpha() -> std::io::Result<()> {
    let mut pose = ScenePose::stored();
    pose.multiply_alpha(2, 0.25)?;
    assert_eq!(pose.node(0).colour_rate[3], 0.25);
    assert_eq!(pose.node(1).colour_rate[3], 0.25);
    assert!(pose.node(0).colour_rate_written);
    Ok(())
}
