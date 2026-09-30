use super::*;

#[test]
fn a_missing_source_fails_once_and_finishes() {
    let mut service = LoadingService::default();
    service.start(Job::Models {
        path: PathBuf::from("this-path-does-not-exist-lycoris"),
    });
    let mut failed = 0;
    let mut finished = false;
    // Bounded by wall time, not by a scheduling-dependent yield count: the
    // coordinator thread may be starved for a while under a loaded machine.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        for update in service.poll() {
            match update {
                Update::Failed(_) => failed += 1,
                Update::Finished { .. } => finished = true,
                _ => {}
            }
        }
        if finished {
            break;
        }
        thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(finished, "the coordinator must always report completion");
    assert_eq!(failed, 1);
    assert!(!service.busy());
}

#[test]
fn cancel_releases_the_service_without_joining() {
    let mut service = LoadingService::default();
    service.start(Job::Maps {
        path: PathBuf::from("this-path-does-not-exist-lycoris"),
    });
    assert!(service.busy());
    assert_eq!(service.kind(), Some(JobKind::MapIndex));
    service.cancel();
    assert!(!service.busy());
    assert!(service.progress().is_none());
    assert!(service.poll().is_empty());
}

/// A map scene is a selection, like a package: it runs on the same one
/// coordinator with the same progress and Cancel, and it is labelled so the
/// job bar says what is happening.
#[test]
fn a_map_scene_is_a_selection_job_with_its_own_label() {
    let mut service = LoadingService::default();
    service.start(Job::MapScene {
        path: PathBuf::from("this-path-does-not-exist-lycoris"),
        map: 6,
        controls: Box::new(crate::map_view::EnvironmentControls::default()),
    });
    assert_eq!(service.kind(), Some(JobKind::MapScene));
    assert_eq!(JobKind::MapScene.label(), "Preparing map scene");
    assert!(service.progress().is_some());
    service.cancel();
    assert!(!service.busy());
}

/// The regression the Maps browser hung on: the coordinator dispatches a
/// map scene and returns in milliseconds, while the decode that answers it
/// takes far longer. `Finished` retires the service and drops the update
/// receiver, so it must be sent only once every worker has finished, or the
/// answer is delivered into a dead channel and the browser waits for ever.
///
/// Skips with a printed reason when `LYCORIS_GAME_PATH` is unset, so the
/// suite still runs without game data.
#[test]
fn a_map_scene_answer_always_precedes_finished() {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return;
    };
    let path = PathBuf::from(path);
    if !path.exists() {
        println!("skipped: LYCORIS_GAME_PATH does not exist");
        return;
    }
    let mut service = LoadingService::default();
    service.start(Job::MapScene {
        path,
        map: 6,
        controls: Box::new(crate::map_view::EnvironmentControls::default()),
    });
    let mut answered = false;
    let mut finished = false;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while std::time::Instant::now() < deadline && !finished {
        for update in service.poll() {
            match update {
                Update::MapScene { map, result } => {
                    assert_eq!(map, 6);
                    assert!(result.is_ok(), "map 6 must prepare: {:?}", result.err());
                    assert!(!finished, "an answer arrived after Finished");
                    answered = true;
                }
                Update::Finished { .. } => finished = true,
                Update::Failed(error) => panic!("map 6 preparation failed: {error}"),
                _ => {}
            }
        }
        thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(finished, "the coordinator must always report completion");
    assert!(
        answered,
        "Update::MapScene must be delivered before Update::Finished retires the receiver"
    );
}

#[test]
fn worker_ceiling_matches_the_plan() {
    assert_eq!(DECODE_WORKERS, 2);
    assert_eq!(WORK_DEPTH, DECODE_WORKERS);
}
