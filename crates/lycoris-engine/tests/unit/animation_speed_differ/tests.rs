use super::*;

#[test]
fn checkpoint_and_digest_keep_native_rate() {
    let mut state = AnimationSpeedFromDiffer::default();
    state.set_rate(3.5);
    let saved = state;
    state.set_rate(0.0);
    assert_ne!(state, saved);
    let mut words = Vec::new();
    saved.fold_digest(|word| words.push(word));
    assert_eq!(words, vec![3.5f32.to_bits()]);
}
