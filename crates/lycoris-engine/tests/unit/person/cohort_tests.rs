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
