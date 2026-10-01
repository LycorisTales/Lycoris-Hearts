use super::*;
use crate::debug_free_camera::{MODEL_INDEX, marker};
use lycoris_engine::debug_actions::DebugFreeCameraFrame;

fn frame(alpha: f32) -> DebugFreeCameraFrame {
    DebugFreeCameraFrame {
        marker_position: [10., 30., -5.],
        marker_quaternion: [0., 1., 0., 0.],
        marker_alpha: alpha,
        hud: None,
    }
}

fn first_rgba(build: &PackageBuild) -> [u8; 4] {
    let bytes = &build.vertex_bytes[COLOUR_LANE_OFFSET..COLOUR_LANE_OFFSET + COLOUR_LANE_BYTES];
    [bytes[0], bytes[1], bytes[2], bytes[3]]
}

#[test]
fn target_raw_alpha_reaches_full_and_colour_only_uploads_with_and_without_scene_lights()
-> io::Result<()> {
    let mut supplied = materials::LightBindings::empty("synthetic scene manager".into());
    supplied.ambient = [0.5, 0.75, 1., 1.];
    supplied.manager_340[3] = 0.75;
    for (lights, rgb, alpha_bytes) in [
        (None, [0, 0, 0], [255, 185, 64, 0, 0]),
        (Some(&supplied), [127, 24, 32], [192, 139, 48, 0, 0]),
    ] {
        let mut content = PreparedSceneContent::default();
        let (package, placement) = marker(&frame(2.));
        content.prepare_picture(
            &[package],
            &[placement],
            lights,
            None,
            SceneOptions::default(),
            None,
        )?;
        assert_eq!(content.builds.len(), 1);
        assert_eq!(content.builds[0].positions.len(), 24);
        assert_eq!(
            first_rgba(&content.builds[0]),
            [rgb[0], rgb[1], rgb[2], alpha_bytes[0]]
        );
        let original_positions = content.builds[0].positions.clone();
        let context = ContentContext::new(SceneOptions::default(), lights);
        for (alpha, expected) in [2., 1.45, 0.5, 0., -0.05].into_iter().zip(alpha_bytes) {
            let (package, placement) = marker(&frame(alpha));
            shade_only_content(
                placement.as_ref(),
                &context,
                package.colour_rate,
                &mut content.builds[0],
            )?;
            assert_eq!(
                first_rgba(&content.builds[0]),
                [rgb[0], rgb[1], rgb[2], expected]
            );
            assert_eq!(content.builds[0].positions, original_positions);
            assert!(
                content.builds[0]
                    .paint()
                    .iter()
                    .all(|item| item.bucket == 0 && item.blend == BlendMode::Opaque)
            );
            assert_eq!(content.builds[0].stats.shaded_records, 8);

            // The ordinary full write must agree with the retained colour
            // rewrite for the same raw alpha, including its clamp/truncation.
            let (package, placement) = marker(&frame(alpha));
            let mut fresh = PreparedSceneContent::default();
            fresh.prepare_picture(
                &[package],
                &[placement],
                lights,
                None,
                SceneOptions::default(),
                None,
            )?;
            assert_eq!(content.builds[0].vertex_bytes, fresh.builds[0].vertex_bytes);
        }
    }
    Ok(())
}

#[test]
fn target_manager_fallback_never_changes_unlit_peer_packages_or_leaks_after_failure()
-> io::Result<()> {
    let (target, target_placement) = marker(&frame(0.));
    let (mut peer, peer_placement) = marker(&frame(0.));
    peer.model_index = 32;
    let mut content = PreparedSceneContent::default();
    content.prepare_picture(
        &[target, peer],
        &[target_placement, peer_placement],
        None,
        None,
        SceneOptions::default(),
        None,
    )?;
    assert_eq!(first_rgba(&content.builds[0]), [0, 0, 0, 0]);
    assert_eq!(first_rgba(&content.builds[1]), [255, 32, 32, 128]);
    assert!(content.builds[0].shade.lit_scene);
    assert!(!content.builds[1].shade.lit_scene);

    let (mut malformed, placement) = marker(&frame(2.));
    assert_eq!(malformed.model_index, MODEL_INDEX);
    malformed.bytes = &[0xff; 32];
    let mut context = ContentContext::new(SceneOptions::default(), None);
    let mut build = PackageBuild::new(None);
    let mut diagnostics = Vec::new();
    assert!(
        prepare_package_content(
            None,
            &malformed,
            placement.as_ref(),
            &mut context,
            &mut diagnostics,
            &mut build
        )
        .is_err()
    );
    assert!(
        context.lights.is_none(),
        "failed marker preparation must restore its shared context"
    );
    Ok(())
}
