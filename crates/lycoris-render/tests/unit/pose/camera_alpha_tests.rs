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

#[test]
fn a_per_object_alpha_names_its_own_node_and_no_other() -> std::io::Result<()> {
    let mut pose = ScenePose::stored();
    pose.multiply_node_alphas(4, &[(1, 0.5), (3, 0.25)])?;
    assert_eq!(pose.node(0).colour_rate[3], 1.0);
    assert!(!pose.node(0).colour_rate_written);
    assert_eq!(pose.node(1).colour_rate[3], 0.5);
    assert!(pose.node(1).colour_rate_written);
    assert!(pose.node(1).extends_transparent());
    assert_eq!(pose.node(2).colour_rate[3], 1.0);
    assert_eq!(pose.node(3).colour_rate[3], 0.25);

    pose.multiply_node_alphas(4, &[(2, 1.0)])?;
    assert!(!pose.node(2).colour_rate_written);
    // It multiplies, as the engine's own `+0x570` write does over whatever
    // `+0x560`/`+0x820`/`+0x830` already hold.
    pose.multiply_node_alphas(4, &[(1, 0.5)])?;
    assert_eq!(pose.node(1).colour_rate[3], 0.25);
    // A node outside the tree is refused rather than growing the pose.
    assert!(pose.multiply_node_alphas(4, &[(4, 0.5)]).is_err());
    Ok(())
}
