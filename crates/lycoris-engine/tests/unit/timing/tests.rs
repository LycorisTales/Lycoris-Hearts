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

#[test]
fn a_stage_charged_twice_accumulates_rather_than_replacing() {
    let mut timer = RunTimer::start();
    timer.charge(RunStage::ScriptWorld);
    let after_first = timer.partial().script_world;
    std::thread::yield_now();
    timer.charge(RunStage::AnimationDynamics);
    timer.charge(RunStage::ScriptWorld);
    assert!(timer.partial().script_world >= after_first);
    let timings = timer.finish();
    assert!(timings.accounts_for_total());
}

#[test]
fn an_unfinished_run_reports_zero_for_the_phases_it_never_reached() {
    let mut timer = RunTimer::start();
    timer.charge(RunStage::ScriptWorld);
    let partial = timer.partial();
    assert_eq!(partial.animation_dynamics, Duration::ZERO);
    assert_eq!(partial.publication, Duration::ZERO);
    assert_eq!(partial.total, Duration::ZERO);
}

#[test]
fn the_stage_table_states_the_plan_budgets_and_the_report_codes() {
    assert_eq!(RunStage::ScriptWorld.budget_ms(), 2.0);
    assert_eq!(RunStage::AnimationDynamics.budget_ms(), 2.0);
    assert_eq!(RunStage::Publication.budget_ms(), 0.5);
    let codes: Vec<&str> = RunStage::ALL.iter().map(|stage| stage.code()).collect();
    assert_eq!(codes, ["script_world", "animation_dynamics", "publication"]);
}
