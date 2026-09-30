use super::*;

#[test]
fn routed_request_count_does_not_claim_effect_completion() {
    let mut report = serde_json::json!({"world": {"requests_executed": 17}});
    annotate_execution_count(&mut report);
    assert_eq!(report["world"]["requests_executed"], 17);
    assert_eq!(report["world"]["requests_executed_outcome"], "routed_only");
    assert!(report["world"]["effect_outcome_counts"].is_null());
    assert_eq!(report["execution_counts_are_native_completion"], false);
}
