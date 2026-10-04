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
    assert_eq!(app.set_process_task(3, 4), None);
    assert!(app.publish_task_state(3, 8, true, 0));
    assert_eq!(app.set_process_task(3, 4), Some(0));
    assert_eq!(app.records[0].status, 5);
    assert_eq!(app.mode_task_busy(None), None);
    app.flags_174 |= 4;
    assert_eq!(app.mode_task_busy(None), Some(true));
}

#[test]
fn native_held_field_release_allows_same_call_field_return_registration() {
    let mut app = ApplicationTasks::default();
    let index = app.set_process_task(2, 3).unwrap();
    assert!(app.publish_artifact(TaskArtifact {
        number: 2,
        disk: 28,
        overlay_index: 3,
        sha256: "old field source".into(),
        decoded: vec![1, 2, 3].into(),
    }));
    assert!(app.publish_source_loaded(2));
    assert_eq!(app.records[index].status, 3);
    assert!(app.publish_releasing(2));
    assert_eq!(app.records[index], ProcessTask::default());
    assert!(app.artifacts[index].is_none());
    assert_eq!(app.set_process_task(2, 3), Some(index));
    assert_eq!(app.records[index].status, 1);
    assert_eq!(app.task_readiness(2), 1);
}

#[test]
fn native_release_keeps_loaded_images_and_waits_for_running_task_end() {
    let mut app = ApplicationTasks::default();
    let index = app.set_process_task(4, 3).unwrap();
    let source: std::sync::Arc<[u8]> = vec![4, 5, 6].into();
    assert!(app.publish_artifact(TaskArtifact {
        number: 4,
        disk: 29,
        overlay_index: 4,
        sha256: "battle source".into(),
        decoded: source.clone(),
    }));
    assert!(app.publish_task_state(4, 6, false, 0));
    assert_eq!(app.release_process_task_slot(index), 0);
    assert_eq!(app.records[index].status, 8);
    assert_eq!(app.task_readiness(4), 6);
    assert_eq!(app.release_process_task_slot(index), -1);
    assert_eq!(app.set_process_task(4, 0), Some(index));
    assert_eq!(app.records[index].status, 5);
    assert!(std::sync::Arc::ptr_eq(
        &app.artifacts[index].as_ref().unwrap().decoded,
        &source,
    ));
    assert!(app.publish_started(4));
    assert_eq!(app.release_process_task_slot(index), 0);
    assert_eq!(app.records[index].status, 9);
    assert_eq!(app.task_readiness(4), 7);
    assert_eq!(app.release_process_task_slot(index), -2);
    assert_eq!(app.set_process_task(4, 0), None);
    assert_eq!(app.set_process_task(7, 0), None);
}
