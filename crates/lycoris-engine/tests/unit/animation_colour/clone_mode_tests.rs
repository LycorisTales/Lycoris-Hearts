use super::*;
#[test]
fn clone_mode_requires_metadata_and_tests_nonzero_not_a_single_bit() -> io::Result<()> {
    let mut state = ModelColourState::new(Arc::new(ColourModelLayout { nodes: Vec::new() }))?;
    assert!(state.clone_controller_mode(false).is_err());
    state.main_flags = Some([255, 0]);
    state.sub_flags = Some([0, 128]);
    assert_eq!(
        state.clone_controller_mode(false),
        Ok(CloneControllerMode::ShareInterfaces)
    );
    assert_eq!(
        state.clone_controller_mode(true),
        Ok(CloneControllerMode::Recreate)
    );
    let saved = state.clone();
    let mut before = Vec::new();
    state.fold_digest(&mut |word| before.push(word));
    state.main_flags = Some([255, 2]);
    let mut after = Vec::new();
    state.fold_digest(&mut |word| after.push(word));
    assert_ne!(before, after);
    assert_eq!(
        saved.clone_controller_mode(false),
        Ok(CloneControllerMode::ShareInterfaces)
    );
    assert_eq!(
        state.clone_controller_mode(false),
        Ok(CloneControllerMode::Recreate)
    );
    Ok(())
}
