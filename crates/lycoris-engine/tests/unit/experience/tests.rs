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
