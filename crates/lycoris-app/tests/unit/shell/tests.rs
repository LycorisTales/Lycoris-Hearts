use super::*;

#[test]
fn reset_layout_restores_panels_search_and_camera() {
    let mut shell = Shell::default();
    shell.camera.zoom = 4.0;
    shell.diagnostics = true;
    shell.model_section = ModelSection::Effects;
    for (_, state) in &mut shell.workspaces {
        state.inspector = false;
        state.search = "fps:3".into();
    }
    let before = shell.layout_generation;
    shell.reset_layout();
    assert_ne!(shell.layout_generation, before);
    assert!(!shell.diagnostics);
    assert_eq!(shell.camera, Default::default());
    assert_eq!(shell.model_section, ModelSection::Characters);
    assert!(shell.take_camera_dirty());
    assert!(
        shell
            .workspaces
            .iter()
            .all(|(_, state)| state.inspector && state.search.is_empty())
    );
}

/// The Models sections cover every entity category exactly once; weapons
/// and objects share the Objects section (in-game they are one class) and
/// Maps keep their own workspace (a map row would fall under Other only
/// because `model_index` never produces one).
#[test]
fn the_models_sections_cover_the_entity_categories_once() {
    assert_eq!(ModelSection::ALL.len(), 6);
    for category in Category::ALL {
        for group in [None, Some(0), Some(1), Some(2), Some(3), Some(4)] {
            let owners = ModelSection::ALL
                .iter()
                .filter(|section| ModelSection::of(category, group) == **section)
                .count();
            assert_eq!(owners, 1, "{category:?} group {group:?}");
        }
    }
    assert_eq!(
        ModelSection::of(Category::Weapon, Some(3)),
        ModelSection::Weapons
    );
    assert_eq!(
        ModelSection::of(Category::Object, Some(2)),
        ModelSection::Objects
    );
    // Group 1 (ids 1001-1176, disks 1512-1687) is the enemy band; group 0
    // and any character row without a group stay Characters.
    assert_eq!(
        ModelSection::of(Category::Character, Some(1)),
        ModelSection::Enemies
    );
    assert_eq!(
        ModelSection::of(Category::Character, Some(0)),
        ModelSection::Characters
    );
    assert_eq!(
        ModelSection::of(Category::Character, None),
        ModelSection::Characters
    );
    assert_ne!(ModelSection::Weapons, ModelSection::Objects);
    assert_eq!(Shell::default().model_section, ModelSection::Characters);
}

#[test]
fn failures_and_notes_stay_bounded() {
    let mut shell = Shell::default();
    for index in 0..MAX_MESSAGES * 2 {
        shell.report_failure(format!("failure {index}"));
    }
    assert_eq!(shell.failures.len(), MAX_MESSAGES);
    assert_eq!(
        shell.failures.first().map(String::as_str),
        Some("failure 127")
    );
}

#[test]
fn release_keeps_the_product_workspaces_and_their_own_panels() {
    assert_eq!(Workspace::ALL.len(), 7);
    let shown: Vec<&str> = Workspace::ALL
        .into_iter()
        .filter(|workspace| workspace.shown())
        .map(Workspace::label)
        .collect();
    assert!(shown.contains(&"Profile"), "{shown:?}");
    assert!(
        shown.contains(&"Models") && shown.contains(&"Maps"),
        "{shown:?}"
    );
    assert_eq!(shown.contains(&"Tools"), DEBUG_UI, "{shown:?}");
    for workspace in [Workspace::Models, Workspace::Maps] {
        assert!(workspace.keeps_inspector_in_release());
    }
    for workspace in [Workspace::Cutscenes, Workspace::Movies, Workspace::Profile] {
        assert!(!workspace.keeps_inspector_in_release());
    }
    // Every workspace states what it is, including the new one.
    for workspace in Workspace::ALL {
        assert!(!workspace.label().is_empty());
        assert!(!workspace.description().is_empty());
    }
}

/// F11 toggles cutscene-only fullscreen and Escape only ever leaves it. The
/// third case is the one that matters for the message window: a frame with
/// neither key changes nothing.
#[test]
fn fullscreen_is_toggled_by_f11_and_only_left_by_escape() {
    assert!(next_fullscreen(false, true, false));
    assert!(!next_fullscreen(true, true, false));
    assert!(!next_fullscreen(true, false, true));
    assert!(!next_fullscreen(false, false, true));
    assert!(next_fullscreen(true, false, false));
    assert!(!next_fullscreen(false, false, false));
    // F11 wins over a simultaneous Escape, so the toggle is never ambiguous.
    assert!(next_fullscreen(false, true, true));
}

/// A script-owned movie is the event's picture and is shown under the
/// event's aspect setting and the event's fullscreen state; the Movies
/// workspace's own movie is shown under the workspace's. The defect was
/// that the first case read the second's fields, so a movie in cutscene
/// fullscreen viewing was told it was neither fullscreen nor 16:9.
#[test]
fn a_script_movie_is_shown_under_the_events_aspect_and_fullscreen_state() {
    use lycoris_render::view::DisplayMode::{FourThree, SixteenNine};
    let cutscene_wide_fullscreen = (SixteenNine, true);
    let workspace_default = (FourThree, false);
    let mode = movie_view_mode(
        Workspace::Cutscenes,
        cutscene_wide_fullscreen,
        workspace_default,
    );
    assert_eq!(mode.display, SixteenNine);
    assert!(mode.picture_only);
    // Windowed cutscene: the picture is not alone, so the status line has
    // a side HUD to live in.
    let mode = movie_view_mode(
        Workspace::Cutscenes,
        (FourThree, false),
        (SixteenNine, true),
    );
    assert_eq!(mode.display, FourThree);
    assert!(!mode.picture_only);
    // The Movies workspace keeps its own selector and its own cinema mode.
    let mode = movie_view_mode(Workspace::Movies, (FourThree, true), (SixteenNine, true));
    assert_eq!(mode.display, SixteenNine);
    assert!(mode.picture_only);
    assert_eq!(
        movie_view_mode(Workspace::Movies, (SixteenNine, true), workspace_default),
        crate::movie_view::MovieViewMode::default(),
    );
}

#[test]
fn only_the_visible_cutscene_scene_uses_picture_pacing() {
    assert!(cutscene_picture_owns_display(Workspace::Cutscenes, false));
    assert!(
        !cutscene_picture_owns_display(Workspace::Cutscenes, true),
        "queued or active script movies retain their decoder repaint cadence"
    );
    for workspace in [
        Workspace::Maps,
        Workspace::Models,
        Workspace::Movies,
        Workspace::Profile,
    ] {
        assert!(!cutscene_picture_owns_display(workspace, false));
        assert!(!cutscene_picture_owns_display(workspace, true));
    }
}

/// The Profile workspace's binding reaches playback and nothing else does.
#[test]
fn the_profile_tab_binds_the_next_play_and_nothing_by_default() {
    let mut shell = Shell::default();
    shell.push_profile_binding();
    assert_eq!(shell.cutscenes.profiles.next_play_profile_name(), None);
    shell.profile_tab.apply_to_next_play = true;
    shell.profile_tab.name = "fresh-4736".to_owned();
    assert_eq!(
        crate::profile_model::set_flag(&mut shell.profile_tab.profile, 4736, Some(true)),
        Ok(())
    );
    // The page opens on the game's own read-only Game start, which is what
    // Play already uses; only the user's own document ever binds.
    shell.push_profile_binding();
    assert_eq!(shell.cutscenes.profiles.next_play_profile_name(), None);
    shell.profile_tab.viewing = crate::profile_tab::Viewing::Own;
    shell.push_profile_binding();
    assert_eq!(
        shell.cutscenes.profiles.next_play_profile_name(),
        Some("fresh-4736")
    );
    shell.profile_tab.apply_to_next_play = false;
    shell.push_profile_binding();
    assert_eq!(shell.cutscenes.profiles.next_play_profile_name(), None);
}

/// The side HUD is built from the presented picture, so with no session it
/// says so instead of inventing a tick.
#[test]
fn the_release_hud_states_the_four_facts_it_was_asked_for() {
    let shell = Shell::default();
    let lines = crate::hud::lines(&shell.hud_facts());
    assert_eq!(lines, ["tick —", "event —", "no map presented"]);
}
