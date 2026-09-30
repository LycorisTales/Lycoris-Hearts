use super::*;
#[test]
fn cross_on_fade_completion_starts_short_fade_in_same_run() {
    let mut controller = BootController {
        state: BootState::LogoFadeIn,
        logo_frames: 0,
        endpoint: None,
    };
    let mut pad = Ps2PadState::default();
    pad.sample(true, CROSS, [128; 4], [0; 12]);
    assert_eq!(
        controller.tick(&pad, BootFeedback::default()),
        vec![BootRequest::Fade {
            to_black: true,
            frames: 15
        }]
    );
    assert_eq!(controller.state(), BootState::LogoFadeOut);
    assert_eq!(controller.logo_frames, 1);
}
#[test]
fn logo_waits_for_fade_and_cross_uses_native_short_fade() {
    let mut controller = BootController::default();
    let mut pad = Ps2PadState::default();
    controller.tick(&pad, BootFeedback::default());
    for _ in 0..200 {
        assert!(
            controller
                .tick(
                    &pad,
                    BootFeedback {
                        fade_working: true,
                        ..BootFeedback::default()
                    }
                )
                .is_empty()
        );
    }
    assert_eq!(controller.state(), BootState::LogoFadeIn);
    controller.tick(&pad, BootFeedback::default());
    pad.sample(true, CROSS, [128; 4], [0; 12]);
    assert_eq!(
        controller.tick(&pad, BootFeedback::default()),
        vec![BootRequest::Fade {
            to_black: true,
            frames: 15
        }]
    );
}
#[test]
fn load_menu_cancel_reloads_title_without_replaying_logos() {
    let mut controller = BootController::return_from_load_menu();
    let pad = Ps2PadState::default();
    assert_eq!(
        controller.tick(&pad, BootFeedback::default()),
        vec![
            BootRequest::InitializeTitle,
            BootRequest::LoadMap {
                slot: 0,
                map: TITLE_MAP
            }
        ]
    );
    assert_eq!(controller.state(), BootState::LoadTitle);
    assert_eq!(
        controller.tick(&pad, BootFeedback::default()),
        vec![BootRequest::ChangeMap { slot: 0, flags: 32 }]
    );
    assert_eq!(
        controller.tick(&pad, BootFeedback::default()),
        vec![
            BootRequest::ConfigureTitleCamera,
            BootRequest::StartTitleScript {
                kind: 3,
                event: TITLE_EVENT,
                entry: TITLE_ENTRY
            }
        ]
    );
    assert_eq!(controller.state(), BootState::TitleScript);
    assert_eq!(controller.endpoint(), None);
}
#[test]
fn title_does_not_invent_an_idle_timeout() {
    let mut controller = BootController {
        state: BootState::TitleScript,
        logo_frames: 0,
        endpoint: None,
    };
    for _ in 0..10_000 {
        assert!(
            controller
                .tick(
                    &Ps2PadState::default(),
                    BootFeedback {
                        title_script_running: true,
                        ..BootFeedback::default()
                    }
                )
                .is_empty()
        );
    }
    assert_eq!(controller.state(), BootState::TitleScript);
}
#[test]
fn full_logo_to_title_obeys_every_native_feedback_gate() {
    let mut controller = BootController::default();
    let pad = Ps2PadState::default();
    let empty = BootFeedback::default();
    assert_eq!(
        controller.tick(&pad, empty),
        vec![
            BootRequest::InitializeTitle,
            BootRequest::LoadMap { slot: 0, map: 990 },
            BootRequest::ShowLogo,
            BootRequest::Fade {
                to_black: false,
                frames: 30
            }
        ]
    );
    controller.tick(&pad, empty);
    assert_eq!(controller.logo_frames, 1);
    for _ in 0..119 {
        assert!(controller.tick(&pad, empty).is_empty());
    }
    assert_eq!(
        controller.tick(&pad, empty),
        vec![BootRequest::Fade {
            to_black: true,
            frames: 30
        }]
    );
    assert!(
        controller
            .tick(
                &pad,
                BootFeedback {
                    fade_working: true,
                    ..empty
                }
            )
            .is_empty()
    );
    assert_eq!(controller.tick(&pad, empty), vec![BootRequest::ReleaseLogo]);
    assert!(controller.tick(&pad, empty).is_empty());
    assert_eq!(
        controller.tick(
            &pad,
            BootFeedback {
                logo_released: true,
                ..empty
            }
        ),
        vec![BootRequest::LoadMap { slot: 0, map: 990 }]
    );
    for feedback in [
        BootFeedback {
            map_loading: true,
            ..empty
        },
        BootFeedback {
            font_loading: true,
            ..empty
        },
    ] {
        assert!(controller.tick(&pad, feedback).is_empty());
    }
    assert_eq!(
        controller.tick(&pad, empty),
        vec![BootRequest::ChangeMap { slot: 0, flags: 32 }]
    );
    assert!(
        controller
            .tick(
                &pad,
                BootFeedback {
                    map_changing: true,
                    ..empty
                }
            )
            .is_empty()
    );
    assert_eq!(
        controller.tick(&pad, empty),
        vec![
            BootRequest::ConfigureTitleCamera,
            BootRequest::StartTitleScript {
                kind: 3,
                event: 256,
                entry: 0
            }
        ]
    );
    assert_eq!(controller.state(), BootState::TitleScript);
}
#[test]
fn confirmed_title_waits_for_fade_and_task_before_explicit_endpoint() {
    for (flags, endpoint) in [
        (0, TitleEndpoint::NewGame),
        (1, TitleEndpoint::ContinueSelectionRequired),
        (3, TitleEndpoint::NewGame),
    ] {
        let mut controller = BootController {
            state: BootState::TitleScript,
            logo_frames: 120,
            endpoint: None,
        };
        let pad = Ps2PadState::default();
        let feedback = BootFeedback {
            flags_930_931: 3,
            flags_928_929: flags,
            field_task_readiness: Some(2),
            ..BootFeedback::default()
        };
        assert_eq!(
            controller.tick(&pad, feedback),
            vec![BootRequest::Fade {
                to_black: true,
                frames: 20
            }]
        );
        assert!(
            controller
                .tick(
                    &pad,
                    BootFeedback {
                        fade_working: true,
                        ..feedback
                    }
                )
                .is_empty()
        );
        assert!(
            controller
                .tick(
                    &pad,
                    BootFeedback {
                        field_task_readiness: Some(1),
                        ..feedback
                    }
                )
                .is_empty()
        );
        assert!(
            controller
                .tick(
                    &pad,
                    BootFeedback {
                        field_task_readiness: None,
                        ..feedback
                    }
                )
                .is_empty()
        );
        assert_eq!(
            controller.tick(&pad, feedback),
            vec![BootRequest::CleanupTitle, BootRequest::Endpoint(endpoint)]
        );
        assert_eq!(controller.endpoint(), Some(endpoint));
        assert!(controller.tick(&pad, feedback).is_empty());
    }
}
#[test]
fn authored_idle_movie_completion_reinitializes_logo_and_restarts_title() {
    let mut controller = BootController {
        state: BootState::TitleScript,
        logo_frames: 120,
        endpoint: None,
    };
    let pad = Ps2PadState::default();
    let feedback = BootFeedback {
        flags_930_931: 2,
        field_task_readiness: Some(2),
        ..BootFeedback::default()
    };
    for _ in 0..100 {
        assert!(
            controller
                .tick(
                    &pad,
                    BootFeedback {
                        title_script_running: true,
                        ..feedback
                    }
                )
                .is_empty()
        );
    }
    assert_eq!(
        controller.tick(&pad, feedback),
        vec![BootRequest::Fade {
            to_black: true,
            frames: 90
        }]
    );
    assert_eq!(
        controller.tick(&pad, feedback),
        vec![BootRequest::CleanupTitle]
    );
    assert_eq!(controller.state(), BootState::Init);
    assert_eq!(controller.endpoint(), None);
    let requests = controller.tick(&pad, feedback);
    assert!(requests.contains(&BootRequest::ShowLogo));
    assert_eq!(controller.logo_frames, 0);
    assert_eq!(controller.state(), BootState::LogoFadeIn);
}
