use super::*;

fn digest(state: &AudioState) -> Vec<u32> {
    let mut words = Vec::new();
    state.fold_digest(&mut |word| words.push(word));
    words
}

#[test]
fn every_bank_stays_pending_until_its_exact_source_is_admitted() {
    let mut state = AudioState::default();
    for slot in [1, 7, 9] {
        assert!(state.apply(&AudioRequestKind::LoadBank {
            slot,
            alias: 10000 + slot as u32
        }));
    }
    let requests = state.pending_sound_banks().collect::<Vec<_>>();
    assert_eq!(
        requests
            .iter()
            .map(|request| request.kind())
            .collect::<Vec<_>>(),
        [0, 4, 5]
    );
    assert!(state.sound_bank_loading());
    for (index, request) in requests.iter().copied().enumerate() {
        assert!(state.admit_sound_bank(request, [index as u8; 32], 64));
        assert_eq!(state.sound_bank_loading(), index < 2);
    }
    assert_eq!(state.pending_sound_banks().count(), 0);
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
fn pending_native_battle_bank_refuses_a_different_alias() {
    let mut state = AudioState::default();
    assert!(state.apply(&AudioRequestKind::LoadBank {
        slot: 1,
        alias: 10000
    }));
    let first = state.pending_sound_banks().next().unwrap();
    assert!(state.apply(&AudioRequestKind::LoadBank {
        slot: 1,
        alias: 10000
    }));
    assert!(!state.apply(&AudioRequestKind::LoadBank {
        slot: 1,
        alias: 10001
    }));
    assert_eq!(state.pending_sound_banks().next(), Some(first));
    assert_eq!(state.battle_bank_aliases[0], Some(10000));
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
