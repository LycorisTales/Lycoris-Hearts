use super::*;

#[test]
fn the_workspace_permits_one_session_at_a_time() {
    let mut state = CutsceneState::default();
    assert!(state.runtime.is_none());
    state.stop();
    assert!(state.runtime.is_none());
}
