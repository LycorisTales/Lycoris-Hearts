use super::*;
#[test]
fn off_map_cohorts_cover_each_person_once_in_four_runs() {
    let mut manager = PersonManager::default();
    let mut counts = [0; PERSON_COUNT];
    for cohort in [1, 2, 3, 0] {
        manager.cohort = cohort;
        for number in 1..PERSON_COUNT as u16 {
            counts[number as usize] += u8::from(act_run_due(&manager, number, 100));
        }
    }
    assert!(counts[1..].iter().all(|&n| n == 1));
}
#[test]
fn current_map_and_special_state_bypass_off_map_budget() {
    let mut manager = PersonManager::default();
    manager.cohort = 3;
    manager.get_mut(22).unwrap().map = 100;
    manager.get_mut(23).unwrap().flags[3] |= 2;
    assert!(act_run_due(&manager, 22, 100));
    assert!(act_run_due(&manager, 23, 100));
    assert!(!act_run_due(&manager, 24, 100));
    let checkpoint = manager.clone();
    manager.cohort = 0;
    manager = checkpoint;
    assert_eq!(manager.cohort, 3);
}
