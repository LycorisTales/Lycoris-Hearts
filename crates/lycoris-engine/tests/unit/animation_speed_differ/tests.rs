use super::*;

#[test]
fn zero_rate_or_absent_animation_preserves_prior_speed() {
    let mut state = AnimationSpeedFromDiffer::default();
    assert_eq!(state.playing_speed([3.0, 4.0, 0.0], true), None);
    state.set_rate(-2.0);
    assert_eq!(state.rate, 2.0);
    assert_eq!(state.playing_speed([3.0, 4.0, 0.0], false), None);
    assert_eq!(state.playing_speed([3.0, 4.0, 0.0], true), Some(2.5));
    assert_eq!(state.playing_speed([0.0; 3], true), Some(0.0));
}

#[test]
fn native_character_clone_starts_with_fresh_submanager22_record() -> std::io::Result<()> {
    use crate::actors::{ActorStore, CloneOutcome, CreateOutcome};
    let mut actors = ActorStore::new();
    let CreateOutcome::Created(source) = actors.create(1, 0, None, 0)? else {
        unreachable!()
    };
    let actor = actors.get_mut(source).unwrap();
    actor.data_attached = true;
    actor.animation_speed_from_differ.set_rate(3.5);
    let CloneOutcome::Created(clone) = actors.create_clone(source, 0, 0x4000_00F0, 1)? else {
        unreachable!()
    };
    assert_eq!(
        actors.get(source).unwrap().animation_speed_from_differ.rate,
        3.5
    );
    assert_eq!(
        actors.get(clone).unwrap().animation_speed_from_differ.rate,
        0.0
    );
    Ok(())
}

#[test]
fn priority_mask_requires_handler_visibility_and_zero_halt() {
    assert!(AnimationSpeedFromDiffer::admitted(true, false, 0));
    assert!(!AnimationSpeedFromDiffer::admitted(false, false, 0));
    assert!(!AnimationSpeedFromDiffer::admitted(true, true, 0));
    assert!(!AnimationSpeedFromDiffer::admitted(true, false, 1));
}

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
