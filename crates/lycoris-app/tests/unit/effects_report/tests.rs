use super::*;

/// Every model and particle packet copies the camera's `TEST_1`
/// (`ChangeParameter` USA 20E89C, particle `PrepareForRendering` USA 201E74),
/// so an ordered scene declares no alpha-test reduction, and the particle rows
/// name what is left: the `ZBUF_1.ZMSK` source and two runtime bucket inputs.
#[test]
fn an_ordered_particle_scene_declares_no_alpha_test_reduction() {
    let scene = SceneFacts {
        kind: SceneKind::Map,
        ordered_submission: true,
        particle_engines: 2,
        ..SceneFacts::default()
    };
    let entries = report(&GraphicsFacts::default(), Some(&scene));
    let alpha_rows = entries
        .iter()
        .filter(|entry| entry.code.starts_with("alpha-test."))
        .count();
    assert_eq!(alpha_rows, 0);
    let find = |code: &str| entries.iter().find(|entry| entry.code == code);
    let state = find("particles.state-unread");
    assert!(state.is_some_and(|entry| entry.detail.contains("ZMSK")));
    let row = find("particles.bucket-overrides-unevaluated");
    assert!(row.is_some_and(|entry| entry.detail.contains("+0x59D")));
    assert!(find("particles.sort-sphere-partial").is_none());
}
