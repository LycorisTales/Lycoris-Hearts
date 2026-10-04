use super::*;
#[test]
fn native_growth_clamps_stats_without_healing_current_hp() {
    let mut record = PersonalData::cleared();
    let b = record.prefix_mut();
    set_i32(b, 0, 75);
    set_i32(b, 4, 95);
    set_i32(b, 8, 20);
    set_i32(b, 12, 110);
    b[0x14..0x16].copy_from_slice(&995i16.to_le_bytes());
    b[0x18..0x1a].copy_from_slice(&(-10i16).to_le_bytes());
    grow(&mut record, [25, 10, 3, 7, 8]);
    let b = record.prefix();
    assert_eq!(i32_at(b, 4), 110);
    assert_eq!(i32_at(b, 0), 75);
    assert_eq!(i16::from_le_bytes(b[0x14..0x16].try_into().unwrap()), 999);
    assert_eq!(i16::from_le_bytes(b[0x18..0x1a].try_into().unwrap()), 0);
    assert_eq!(i16::from_le_bytes(b[0x1c..0x1e].try_into().unwrap()), 7);
    assert_eq!(i16::from_le_bytes(b[0x20..0x22].try_into().unwrap()), 8);
}
#[test]
fn experience_requests_reject_decreases_and_pending_duplicates() {
    let mut s = State::default();
    s.request(1, 100, 99);
    s.request(1, 100, 100);
    assert_eq!(s.stage, 0);
    s.request(1, 100, 150);
    s.request(1, 100, 300);
    s.request(2, 10, 50);
    assert_eq!(s.requests, vec![(1, 50), (2, 40)]);
    assert_eq!(s.stage, 1);
    let mut world = World::new(
        lycoris_core::GameBuild::Usa,
        crate::world::PlaybackPolicy::default(),
    );
    world.experience = s.clone();
    let saved = crate::checkpoint::WorldState::capture(&world);
    world.experience = State::default();
    // The checkpoint must retain pending work before any personal writes.
    assert_eq!(saved.experience, s);
}

struct GrowthAssets;
impl EventAssets for GrowthAssets {
    fn party_experience_threshold(&mut self, _group: u8, level: u8) -> io::Result<Option<i32>> {
        Ok(Some(i32::from(level) * 100))
    }
    fn experience_growth(&mut self, _character: u16, level: u8) -> io::Result<Option<[u8; 5]>> {
        Ok(Some([level, 2, 3, 4, 5]))
    }
}

fn growth_person() -> PersonalData {
    let mut person = PersonalData::cleared();
    for (at, value) in [(0, 15), (4, 40), (8, 10), (12, 100)] {
        set_i32(person.prefix_mut(), at, value);
    }
    for at in [0x14, 0x18, 0x1c, 0x20] {
        person.prefix_mut()[at..at + 2].copy_from_slice(&10i16.to_le_bytes());
        person.prefix_mut()[at + 2..at + 4].copy_from_slice(&5i16.to_le_bytes());
    }
    person.prefix_mut()[0x25] = 1;
    person
}

#[test]
fn result_records_keep_bonus_baseline_and_each_authored_growth_without_healing_hp() {
    let mut person = growth_person();
    let record = reflect(&mut GrowthAssets, 1, 250, &mut person, true).unwrap();
    assert_eq!(record.initial_stats, [50, 15, 15, 15, 15]);
    assert_eq!((record.initial_level, record.final_level), (1, 3));
    assert_eq!(
        (record.initial_experience, record.final_experience),
        (0, 250)
    );
    assert_eq!(
        record.levels,
        [
            LevelGrowth {
                level: 2,
                growth: [2, 2, 3, 4, 5]
            },
            LevelGrowth {
                level: 3,
                growth: [3, 2, 3, 4, 5]
            },
        ]
    );
    assert_eq!(
        (i32_at(person.prefix(), 0), i32_at(person.prefix(), 4)),
        (15, 45)
    );
    let mut saved = record.clone();
    saved.levels[0].growth[0] = 99;
    assert_eq!(record.levels[0].growth[0], 2);
}

#[test]
fn zero_experience_results_are_consumable_before_cooldown_and_block_duplicate_elements() {
    let mut state = State::default();
    assert!(state.request_amount(1, 0, false));
    assert!(state.is_waiting(1));
    assert!(!state.request_amount(1, 500, false));
    state.stage = 3;
    let mut person = growth_person();
    let record = reflect(&mut GrowthAssets, 1, 0, &mut person, true).unwrap();
    state.completed.push(record.clone());
    state.requests.clear();
    state.cooldown = 9.0;
    assert!(!state.is_waiting(1));
    assert!(!state.request_amount(1, 500, false));
    let taken = state.take_parameter(1).unwrap();
    assert_eq!(taken, record);
    assert_eq!(state.cooldown, 9.0);
    assert!(taken.levels.is_empty());
    assert!(state.request_amount(1, 500, false));
    assert!(state.take_parameter(1).is_none());
}

#[test]
fn signed_negative_threshold_is_compared_unsigned_and_experience_wraps_before_cap() {
    struct NegativeThreshold;
    impl EventAssets for NegativeThreshold {
        fn party_experience_threshold(&mut self, _: u8, _: u8) -> io::Result<Option<i32>> {
            Ok(Some(-1))
        }
    }
    let mut person = growth_person();
    person.prefix_mut()[0x50..0x54].copy_from_slice(&(u32::MAX - 4).to_le_bytes());
    let record = reflect(&mut NegativeThreshold, 1, 10, &mut person, true).unwrap();
    assert_eq!((record.final_level, record.final_experience), (1, 5));
    assert!(record.levels.is_empty());
}

#[test]
fn reflected_results_survive_checkpoint_and_are_ready_before_the_strict_cooldown_boundary() {
    use crate::game_state::{ITEM_PARAMETER_BYTES, SessionSeed};
    use lycoris_core::GameBuild;
    use std::sync::Arc;
    let mut seed = SessionSeed::blank(
        GameBuild::Usa,
        "experience-results-fixture".into(),
        Arc::from(vec![0; ITEM_PARAMETER_BYTES]),
    )
    .unwrap();
    let ready = seed.ready_mut().unwrap();
    *ready.state.people.get_mut(1).unwrap() = growth_person();
    let mut world = World::new_session(GameBuild::Usa, crate::world::PlaybackPolicy::default());
    world.install_session_seed(ready.clone());
    assert!(world.experience.request_amount(1, 250, false));
    let mut assets = GrowthAssets;
    world.run_experience(&mut assets, 1.0).unwrap();
    assert_eq!(world.experience.stage, 2);
    world.run_experience(&mut assets, 1.0).unwrap();
    assert_eq!(world.experience.stage, 3);
    assert!(world.experience.is_waiting(1));
    world.run_experience(&mut assets, 1.0).unwrap();
    assert!(!world.experience.is_waiting(1));
    assert_eq!(world.experience.cooldown, 9.0);
    let saved = crate::checkpoint::WorldState::capture(&world);
    let digest = world.seeded_digest("experience-results".into());
    let record = world.experience.take_parameter(1).unwrap();
    assert_eq!(record.levels.len(), 2);
    assert_eq!(saved.experience.completed[0], record);
    assert_ne!(world.seeded_digest("experience-results".into()), digest);
    saved.restore(&mut world).unwrap();
    assert_eq!(world.seeded_digest("experience-results".into()), digest);
    assert_eq!(world.experience.take_parameter(1), Some(record));
    world.run_experience(&mut assets, 9.0).unwrap();
    assert_eq!(world.experience.stage, 3); // strict native <0, not <=0
    world.run_experience(&mut assets, 0.5).unwrap();
    assert_eq!(world.experience.stage, 0);
    assert_eq!(world.experience.cooldown, 10.0);
    assert_eq!(
        total(
            world
                .session_seed
                .as_ref()
                .unwrap()
                .state
                .people
                .get(1)
                .unwrap()
        ),
        250
    );
}
