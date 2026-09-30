use super::*;
use lycoris_engine::animation_driver::PoseSnapshot;

#[test]
fn usa_weapon30_fractional_transition_uses_retained_parent_and_replays() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        return Ok(());
    };
    let (mut assets, build, _) = SourceAssets::open(Path::new(&path))?;
    assert_eq!(build, GameBuild::Usa);
    let clip = ClipAddress {
        disk: DiskIndex(1207),
        set: 4099,
        index: 1,
        slot: 7,
    };
    let layout = assets.actor_colour_layout(clip.disk, Some(1))?.unwrap();
    let mut model = ModelColourState::new(layout)?;
    model.bind_tracks(&assets.animation_binding_tracks(clip)?.unwrap(), false);
    let names: Vec<_> = model.layout.nodes.iter().map(|n| n.name).collect();
    let authored = vec![
        lycoris_engine::dynamics::NodeChannels {
            position: [0.; 3],
            rotation: [0., 0., 0., 1.],
            scale: [1.; 3],
            pivot: lycoris_engine::dynamics::IDENTITY,
            runtime_root: false,
        };
        names.len()
    ];
    let mut live = PoseSnapshot::default();
    live.prepare_nodes(&names, &authored)?;
    let mut pose = ActorPose::default();
    let request = |frame| PoseRequest {
        clip,
        model_selector: Some(1),
        frame,
        blend: 0.,
        snapshot: None,
        include_script_only: false,
        second_controller: false,
        root_only_entries: None,
        link_context: None,
    };
    assets.sample_pose(
        PoseRequest {
            link_context: Some((&live, &model, clip.disk)),
            ..request(468.)
        },
        &mut pose,
    )?;
    live.apply_pose_bound(&pose, None, None, model.main_targets.as_deref());
    let saved = live.clone();
    for state in [&live, &saved] {
        let req = PoseRequest {
            link_context: Some((state, &model, clip.disk)),
            ..request(469.25)
        };
        let frames = assets.link_entry_frames(req, false)?.unwrap();
        assert_eq!(&frames[54][..3], &[Some(469.25), Some(469.), Some(469.)]);
        assets.sample_pose(req, &mut pose)?;
        let fractional = pose.row(54).unwrap().position;
        assets.sample_pose(
            PoseRequest {
                link_context: Some((state, &model, clip.disk)),
                ..request(469.)
            },
            &mut pose,
        )?;
        assert_eq!(fractional, pose.row(54).unwrap().position);
    }
    // The earlier R Hand -> MoveBox transition uses the same branch.
    let mut earlier = PoseSnapshot::default();
    earlier.prepare_nodes(&names, &authored)?;
    assets.sample_pose(
        PoseRequest {
            link_context: Some((&earlier, &model, clip.disk)),
            ..request(284.)
        },
        &mut pose,
    )?;
    earlier.apply_pose_bound(&pose, None, None, model.main_targets.as_deref());
    let frames = assets
        .link_entry_frames(
            PoseRequest {
                link_context: Some((&earlier, &model, clip.disk)),
                ..request(285.25)
            },
            false,
        )?
        .unwrap();
    assert_eq!(&frames[54][..3], &[Some(285.25), Some(285.), Some(285.)]);

    // Only an eligible different target clears +60. A skipped entry
    // between the linked node's position and rotation must preserve it.
    let entries = model.main_entries.as_ref().unwrap();
    let link = *entries
        .iter()
        .find(|e| e.track == 54 && e.channel == 0)
        .unwrap();
    let position = *entries
        .iter()
        .find(|e| e.track == 54 && e.channel == 1)
        .unwrap();
    let rotation = *entries
        .iter()
        .find(|e| e.track == 54 && e.channel == 2)
        .unwrap();
    let other = *entries
        .iter()
        .find(|e| {
            matches!(e.target, ControllerTarget::Node(_))
                && e.target != link.target
                && e.interface == ControllerInterface::Present
        })
        .unwrap();
    for skipped in [false, true] {
        let mut alternate = model.clone();
        let mut intervening = other;
        if skipped {
            intervening.interface = ControllerInterface::Absent;
        }
        alternate.main_entries = Some(vec![link, position, intervening, rotation]);
        let frames = assets
            .link_entry_frames(
                PoseRequest {
                    link_context: Some((&saved, &alternate, clip.disk)),
                    ..request(469.25)
                },
                false,
            )?
            .unwrap();
        assert_eq!(frames[54][1], Some(469.));
        assert_eq!(frames[54][2], Some(if skipped { 469. } else { 469.25 }));
    }
    // An unresolved name is native null, not an instruction to replace
    // the current parent with an invented root. Null != old parent snaps.
    let mut missing = model.clone();
    for node in &mut Arc::make_mut(&mut missing.layout).nodes {
        if node.name.starts_with(b"R Hand") {
            node.name = [0xff; 16];
        }
    }
    let frames = assets
        .link_entry_frames(
            PoseRequest {
                link_context: Some((&saved, &missing, clip.disk)),
                ..request(469.25)
            },
            false,
        )?
        .unwrap();
    assert_eq!(&frames[54][..3], &[Some(469.25), Some(469.), Some(469.)]);
    // The second-controller owner uses its own retained bindings.
    let mut secondary = model.clone();
    secondary.sub_entries = secondary.main_entries.clone();
    let frames = assets
        .link_entry_frames(
            PoseRequest {
                second_controller: true,
                link_context: Some((&saved, &secondary, clip.disk)),
                ..request(469.25)
            },
            false,
        )?
        .unwrap();
    assert_eq!(&frames[54][..3], &[Some(469.25), Some(469.), Some(469.)]);
    // Put the next parent into the live hierarchy in advance. Native
    // compares that pointer BEFORE writing the current parent: no snap.
    assets.sample_pose(
        PoseRequest {
            link_context: Some((&live, &model, clip.disk)),
            ..request(470.)
        },
        &mut pose,
    )?;
    live.apply_pose_bound(&pose, None, None, model.main_targets.as_deref());
    let frames = assets
        .link_entry_frames(
            PoseRequest {
                link_context: Some((&live, &model, clip.disk)),
                ..request(469.25)
            },
            false,
        )?
        .unwrap();
    assert_eq!(&frames[54][..3], &[Some(469.25); 3]);
    Ok(())
}
