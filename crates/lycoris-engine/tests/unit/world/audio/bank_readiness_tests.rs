use super::*;

fn digest(state: &AudioState) -> Vec<u32> {
    let mut words = Vec::new();
    state.fold_digest(&mut |word| words.push(word));
    words
}

#[test]
fn unload_and_reload_rejects_a_completion_from_the_old_incarnation() {
    let mut state = AudioState::default();
    assert!(state.apply(&AudioRequestKind::LoadBank {
        slot: 2,
        alias: 10001
    }));
    let old = state.pending_sound_banks().next().unwrap();
    assert!(state.unload_sound_bank(2));
    assert!(state.apply(&AudioRequestKind::LoadBank {
        slot: 2,
        alias: 10001
    }));
    let new = state.pending_sound_banks().next().unwrap();
    assert_ne!(old.serial, new.serial);
    assert!(!state.admit_sound_bank(old, [7; 32], 200));
    assert!(state.sound_bank_loading());
    assert!(state.admit_sound_bank(new, [8; 32], 201));
    assert_eq!(
        state.prepared_battle_banks[1].unwrap().content_digest,
        [8; 32]
    );
}

#[test]
fn an_absent_source_ends_the_load_with_nothing_prepared() {
    let mut state = AudioState::default();
    state.apply(&AudioRequestKind::LoadBank {
        slot: 2,
        alias: 10001,
    });
    let absent = state.pending_sound_banks().next().unwrap();
    assert!(state.abandon_sound_bank(absent));
    assert!(!state.sound_bank_loading(), "nothing waits on the load");
    assert!(state.prepared_battle_banks[1].is_none());
    assert!(!state.abandon_sound_bank(absent), "only once");
}

#[test]
fn readiness_and_admitted_content_survive_checkpoint_and_change_digest() {
    let mut state = AudioState::default();
    state.apply(&AudioRequestKind::LoadBank { slot: 9, alias: 25 });
    let mut checkpoint = state.clone();
    assert_eq!(state, checkpoint);
    assert_eq!(digest(&state), digest(&checkpoint));
    let request = checkpoint.pending_sound_banks().next().unwrap();
    assert!(checkpoint.admit_sound_bank(request, [4; 32], 512));
    assert!(state.sound_bank_loading());
    assert!(!checkpoint.sound_bank_loading());
    assert_ne!(digest(&state), digest(&checkpoint));
    let mut changed_source = checkpoint.clone();
    changed_source
        .prepared_event_bank
        .as_mut()
        .unwrap()
        .content_digest[0] ^= 1;
    assert_ne!(digest(&checkpoint), digest(&changed_source));
}

#[test]
fn failed_bank_can_be_requested_again_without_accepting_stale_completion() {
    let mut state = AudioState::default();
    let load = AudioRequestKind::LoadBank { slot: 9, alias: 7 };
    assert!(state.apply(&load));
    let first = state.pending_event_bank.unwrap();
    assert!(!state.apply(&AudioRequestKind::LoadBank { slot: 9, alias: 8 }));
    assert_eq!(state.pending_event_bank, Some(first));
    assert!(state.abandon_sound_bank(first));
    assert!(state.apply(&load));
    let retry = state.pending_event_bank.unwrap();
    assert_ne!(first.serial, retry.serial);
    assert!(!state.admit_sound_bank(first, [0; 32], 16));
    assert!(state.admit_sound_bank(retry, [1; 32], 16));
}
