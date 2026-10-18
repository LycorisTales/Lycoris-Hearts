//! USA source witness for the original Playtest3 seated-Leonard capture.
//! Historical executable/transcript metadata is adapted only in memory by
//! the existing research reader; the saved input and original files stay intact.
use super::research_state::{open_source_state, replay_source_step};
use lycoris_engine::world::EventAssets;
use std::{fs, io, path::PathBuf};

#[test]
#[ignore = "requires the original S2 capture0002 and LYCORIS_GAME_PATH"]
fn playtest3_seated_bustup_uses_source_signal_and_published_anchor() -> io::Result<()> {
    let path = |key: &str| {
        std::env::var_os(key)
            .map(PathBuf::from)
            .ok_or_else(|| io::Error::other(format!("{key} required")))
    };
    let source_path = path("LYCORIS_GAME_PATH")?;
    let (mut session, _, target) =
        open_source_state(&path("LYCORIS_RESEARCH_STATE")?, &source_path)?;
    assert_eq!(
        target, 288,
        "this witness uses the untouched S2 capture0002 input"
    );
    let (mut source_assets, build, _) = lycoris_session_assets::SourceAssets::open(&source_path)?;
    assert_eq!(build, lycoris_core::GameBuild::Usa);
    let mut observations = Vec::new();
    for _ in 0..target {
        replay_source_step(&mut session, target)?;
        if session.tick().0 < 280 {
            continue;
        }
        let world = session.world();
        assert_eq!(world.map.displayed, Some(163));
        let portrait = *world
            .messages
            .bustup
            .slots()
            .iter()
            .flatten()
            .find(|slot| slot.character.character == 96)
            .ok_or_else(|| io::Error::other("captured Leonard portrait missing"))?;
        let clone = world.actors.get(portrait.clone.unwrap()).unwrap().clone();
        let original = world.actors.get(clone.clone_of.unwrap()).unwrap().clone();
        let clip = clone
            .animation
            .clip
            .ok_or_else(|| io::Error::other("clone main controller absent"))?;
        let frame = original.anim.counter();
        let signal = source_assets
            .animation_signal(clip, b"BustupBase", frame)?
            .ok_or_else(|| io::Error::other("source BustupBase section signal absent"))?;
        assert!(
            signal + 0.01 >= 1.0,
            "the actual seated motion requests the native anchor adjustment"
        );
        let anchor_index = clone.animation.applied.node_named(b"BustupBase").unwrap();
        let anchor = clone.animation.applied.point(anchor_index).unwrap();
        let anchor_object =
            clone.animation.colours.as_ref().unwrap().layout.nodes[anchor_index].object;
        let bip01 = clone
            .animation
            .applied
            .point(clone.animation.applied.node_named(b"Bip01").unwrap())
            .unwrap();
        assert_eq!(anchor.position[1].to_bits(), bip01.position[1].to_bits());
        assert!(
            bip01.position[1].abs() > 1.0,
            "the selected motion places its skeleton root away from the clone origin"
        );
        let original_anchor = original
            .animation
            .applied
            .point(
                original
                    .animation
                    .applied
                    .node_named(b"BustupBase")
                    .unwrap(),
            )
            .unwrap();
        assert_ne!(
            original_anchor.position[1].to_bits(),
            anchor.position[1].to_bits(),
            "portrait correction leaves the gameplay actor's anchor alone"
        );
        let file = clone.file.unwrap();
        let model = source_assets
            .selected_model_chain_for_probe(file.disk, clone.modelling_selector)?
            .ok_or_else(|| io::Error::other("selected portrait model absent"))?
            .to_vec();
        let segments = lycoris_formats::chain::segments(&model, 65_536)?;
        let tree_segment = segments
            .iter()
            .find(|segment| {
                segment.magic == *b"FSS\0" && segment.offset == anchor_object.tree_offset
            })
            .ok_or_else(|| io::Error::other("selected portrait hierarchy absent"))?;
        let tree = lycoris_formats::ssf::parse(tree_segment, 65_536, 65_536)?;
        let lease = session
            .latest()
            .ok_or_else(|| io::Error::other("portrait publication missing"))?;
        let publication = lease
            .snapshot()
            .poses
            .iter()
            .find(|pose| pose.actor == clone.id)
            .ok_or_else(|| io::Error::other("clone pose publication missing"))?;
        let retained = publication
            .tracks
            .local_transforms()
            .iter()
            .find(|local| local.object == anchor_object)
            .ok_or_else(|| io::Error::other("retained anchor publication missing"))?;
        assert_eq!(retained.position, anchor.position);
        assert_eq!(retained.rotation, anchor.rotation);
        assert_eq!(retained.scale, anchor.scale);
        let (pose, _) = lycoris_render::pose::ScenePose::from_published(
            &tree,
            tree_segment.offset,
            &lycoris_render::published::PublishedActor::from_pose(publication),
        )?;
        assert_eq!(
            pose.node(retained.object.node).position,
            Some(anchor.position)
        );
        let worlds = lycoris_render::pose::evaluate_tree_posed(
            &tree,
            tree_segment.offset,
            lycoris_render::published::placement_matrix(clone.placement)?,
            lycoris_assets::transform::ScaleFlagMode::ForceInherit,
            65_536,
            &pose,
        )?;
        let matrix = worlds[retained.object.node].unwrap().world;
        let camera_anchor = [matrix[0][3], matrix[1][3], matrix[2][3]];
        let camera = crate::scene_pass::bustup_game_camera(
            &crate::scene_pass::BustupDraw {
                slot: portrait.slot(),
                offset: portrait.offset(),
                rotation: portrait.offset_rotation(),
                nudge: portrait.camera_nudge(),
                widescreen: true,
                scissor: clone.scissor,
            },
            &matrix,
        )?;
        // The camera hangs off the anchor's whole frame (USA 002EEB64).
        let offset = portrait.offset();
        let expected_y = matrix[1][3] - matrix[1][1] * offset[1] + matrix[1][2] * offset[2];
        assert!((camera.world()[1][3] - expected_y).abs() < 0.001);
        observations.push(serde_json::json!({
            "tick": lease.snapshot().tick.0, "clip": clip.to_string(), "source_frame": frame,
            "signal": signal, "bip01_local": bip01.position, "anchor_local": anchor.position,
            "source_anchor_local": original_anchor.position, "anchor_world": camera_anchor,
            "camera_world": camera.world(),
        }));
    }
    assert_eq!(observations.len(), 9);
    if let Some(path) = std::env::var_os("LYCORIS_BUSTUP_WITNESS_OUT") {
        fs::write(
            path,
            serde_json::to_vec_pretty(&observations).map_err(io::Error::other)?,
        )?;
    }
    Ok(())
}
