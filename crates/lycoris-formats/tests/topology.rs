use lycoris_formats::topology::triangles;
#[test]
fn strip_winding_resets_and_checks_budget() -> std::io::Result<()> {
    assert_eq!(
        triangles(&[4, 1, 3], 8, 3)?,
        [[0, 1, 2], [1, 3, 2], [5, 6, 7]]
    );
    assert!(triangles(&[4, 1, 3], 8, 2).is_err());
    assert!(triangles(&[4], 3, 100).is_err());
    assert!(triangles(&[u32::MAX, 1], 0, 100).is_err());
    assert!(triangles(&[0, 1, 2], 3, 0)?.is_empty());
    Ok(())
}
