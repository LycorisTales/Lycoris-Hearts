use super::*;

#[test]
fn native_readiness_table_and_first_slot_order() {
    let mut app = ApplicationTasks::default();
    assert_eq!(app.set_process_task(3, 2), Some(0));
    assert_eq!(app.set_process_task(2, 0), Some(1));
    assert_eq!(app.first_ready_task_number(), 0);
    assert!(app.publish_task_state(3, 4, false, 0));
    assert_eq!(app.task_readiness(3), 2);
    assert!(app.publish_task_state(2, 7, true, 0));
    assert_eq!(app.task_readiness(2), 5);
    assert!(app.publish_task_state(3, 7, true, 1));
    assert_eq!(app.first_ready_task_number(), 3);
    assert!(app.publish_task_state(3, 8, false, 0));
    assert_eq!(app.first_ready_task_number(), 0);
    assert!(app.publish_task_state(2, 7, true, 1));
    assert_eq!(app.first_ready_task_number(), 2);
}

#[test]
fn title_preload_order_preserves_camp_before_field_selector12() {
    let mut app = ApplicationTasks::default();
    assert!(app.register_title_preloads());
    assert_eq!(app.records[0].number, 1);
    assert_eq!(app.records[1].number, 3);
    assert_eq!(app.records[1].readiness(), 1);
    assert_eq!(app.records[2].number, 2);
    assert_eq!(app.records[2].flags, 3);
    assert!(app.retire_title_at_field_transition());
    let bytes: std::sync::Arc<[u8]> = vec![1, 2, 3].into();
    assert!(app.publish_artifact(TaskArtifact {
        number: 3,
        disk: 30,
        overlay_index: 5,
        sha256: "camp".into(),
        decoded: bytes.clone()
    }));
    assert!(app.publish_preloaded(3));
    assert_eq!(app.records[1].readiness(), 3);
    assert!(app.publish_artifact(TaskArtifact {
        number: 2,
        disk: 28,
        overlay_index: 3,
        sha256: "field".into(),
        decoded: bytes
    }));
    assert!(app.publish_source_loaded(2));
    assert_eq!(app.task_readiness(2), 2);
    assert!(app.publish_started(2));
    assert_eq!(app.first_ready_task_number(), 2);
    assert!(app.publish_started(3));
    assert_eq!(app.first_ready_task_number(), 3);
}

#[test]
fn install_reuse_and_busy_mode() {
    let mut app = ApplicationTasks::default();
    assert_eq!(app.set_process_task(0, 0), None);
    assert_eq!(app.set_process_task(17, 0), None);
    assert_eq!(app.set_process_task(3, 2), Some(0));
    assert_eq!(app.set_process_task(3, 2), None);
    assert!(app.publish_task_state(3, 6, true, 0));
    assert_eq!(app.set_process_task(3, 4), Some(0));
    assert_eq!(app.records[0].status, 5);
    assert_eq!(app.mode_task_busy(None), None);
    app.flags_174 |= 4;
    assert_eq!(app.mode_task_busy(None), Some(true));
}
