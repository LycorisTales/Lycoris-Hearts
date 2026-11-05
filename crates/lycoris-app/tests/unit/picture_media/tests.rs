use super::*;

#[test]
fn persistence_media_retains_disabled_history_and_rejects_corruption() {
    let pixels: Vec<_> = (0..128 * 256 * 4).map(|index| (index * 17) as u8).collect();
    let saved = PersistenceMediaState::new(Some(pixels.clone())).unwrap();
    let wire = serde_json::to_vec(&saved).unwrap();
    let mut restored: PersistenceMediaState = serde_json::from_slice(&wire).unwrap();
    restored.validate().unwrap();
    assert_eq!(restored.history.as_deref(), Some(pixels.as_slice()));
    assert!(PersistenceMediaState::new(Some(vec![0; 128 * 256 * 4 - 1])).is_err());
    assert_eq!(
        PersistenceMediaState::new(None).unwrap(),
        PersistenceMediaState::default()
    );
}
