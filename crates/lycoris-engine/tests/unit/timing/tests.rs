use super::*;

#[test]
fn every_stage_is_charged_exclusively_and_the_parts_sum_to_the_run() {
    let mut timer = RunTimer::start();
    std::thread::yield_now();
    timer.charge(RunStage::ScriptWorld);
    std::thread::yield_now();
    timer.charge(RunStage::AnimationDynamics);
    std::thread::yield_now();
    timer.charge(RunStage::Publication);
    let timings = timer.finish();
    assert!(timings.accounts_for_total());
    assert_eq!(
        timings.staged().saturating_add(timings.epilogue),
        timings.total
    );
    assert!(timings.staged() <= timings.total);
}
