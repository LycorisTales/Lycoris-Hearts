use lycoris_assets::transform::{self, ScaleFlagMode};
use lycoris_engine::{
    actors::ActorId,
    animation_driver::TrackPose,
    session::{ActorPosePresentation, PosePage, PublishedLinkParent, PublishedTrack},
};
use lycoris_formats::{
    chain, fas,
    source::{DEFAULT_READ_LIMIT, open_source},
    ssf,
    vfs::Vfs,
};
use lycoris_render::{
    pose::{self, ScenePose},
    published::PublishedActor,
};
use std::io;

fn name(bytes: &[u8]) -> [u8; 16] {
    let mut out = [0; 16];
    out[..bytes.len()].copy_from_slice(bytes);
    out
}
fn publication(parent: Option<[u8; 16]>) -> ActorPosePresentation {
    ActorPosePresentation {
        actor: ActorId {
            index: 3,
            generation: 1,
        },
        clip: None,
        frame: 286.0,
        blend: 0.0,
        refusals: 0,
        blended_channels: 0,
        unbound_channels: 0,
        cut_channels: 0,
        link_parents: Vec::new(),
        target_rolls: Vec::new(),
        tracks: PosePage::shared(vec![PublishedTrack {
            name: name(b"Weapon30"),
            pose: TrackPose {
                link_parent_name: parent,
                ..TrackPose::default()
            },
        }]),
        billboards: Vec::new(),
        object_colours: None,
        dynamics: Vec::new(),
        truncated: 0,
    }
}

#[test]
fn weapon30_named_link_changes_the_final_hierarchy_and_survives_publication() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        return Ok(());
    };
    let source = open_source(&std::path::PathBuf::from(path), DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let mut vfs = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let package = vfs.read(&"1207#0.1/1~0".parse()?)?;
    let animation_bytes = vfs.read(&"1207#4.3/2".parse()?)?;
    let segments = chain::segments(&package, 4096)?;
    let fss = segments
        .iter()
        .find(|s| s.magic == *b"FSS\0")
        .ok_or_else(|| io::Error::other("FSS missing"))?;
    let tree = ssf::parse(fss, 65536, 65536)?;
    let animation = fas::parse(&animation_bytes, 4096, fas::Limits::default())?
        .ok_or_else(|| io::Error::other("FAS missing"))?;
    assert_eq!(animation.duration, 740.0);
    let track = &animation.tracks[54];
    assert_eq!(track.name_bytes(), b"Weapon30");
    assert!(!track.script_only());
    let channel = &track.channels[0];
    assert_eq!(channel.type_id, 26);
    let fas::Keys::Named(keys) = &channel.keys else {
        panic!("id26 names missing")
    };
    assert_eq!(
        keys.iter().map(|k| k.time).collect::<Vec<_>>(),
        [0.0, 0.0, 286.0, 470.0]
    );
    assert_eq!(&keys[2].name[..7], b"MoveBox");
    let hierarchy = tree.hierarchy()?;
    assert_eq!(hierarchy.parents[64], Some(54)); // authored R Hand parent
    let root = transform::translated_root([0.; 3])?;
    for (frame, parent) in [(285.0, 54), (286.0, 1), (469.0, 1), (470.0, 54)] {
        let pose = ScenePose::sample(&tree, fss.offset, &animation, frame, false)?;
        assert_eq!(pose.node(64).link_parent, Some(parent), "frame {frame}");
        let worlds = pose::evaluate_tree_posed(
            &tree,
            fss.offset,
            root,
            ScaleFlagMode::ForceInherit,
            65536,
            &pose,
        )?;
        let node = &tree.nodes[64];
        let expected = transform::compose_node(
            pose.node(64).local_transform(node.local_transform()?),
            node.pivot_transform()?,
            Some(&worlds[parent].as_ref().unwrap().base),
            node.authored_render_flags()?,
            ScaleFlagMode::ForceInherit,
        )?;
        assert_eq!(
            worlds[64].as_ref().unwrap().world,
            expected.world,
            "final matrix did not follow link at {frame}"
        );
        assert_eq!(worlds[64].as_ref().unwrap().base, expected.base);
        if parent == 1 {
            let authored = transform::compose_node(
                pose.node(64).local_transform(node.local_transform()?),
                node.pivot_transform()?,
                Some(&worlds[54].as_ref().unwrap().base),
                node.authored_render_flags()?,
                ScaleFlagMode::ForceInherit,
            )?;
            assert_ne!(
                expected.world, authored.world,
                "active link is inert at {frame}"
            );
        }
    }
    let linked = publication(Some(name(b"MoveBox")));
    let restored = linked.clone();
    assert_eq!(linked.tracks.digest(), restored.tracks.digest());
    assert_ne!(
        linked.tracks.digest(),
        publication(Some(name(b"Bip01 R Hand"))).tracks.digest()
    );
    assert_ne!(linked.tracks.digest(), publication(None).tracks.digest());
    let (scene, _) =
        ScenePose::from_published(&tree, fss.offset, &PublishedActor::from_pose(&restored))?;
    assert_eq!(scene.node(64).link_parent, Some(1));
    let (missing, _) = ScenePose::from_published(
        &tree,
        fss.offset,
        &PublishedActor::from_pose(&publication(Some(name(b"MissingNode")))),
    )?;
    assert_eq!(
        missing.node(64).link_parent,
        None,
        "null SearchNameCached must skip parent store"
    );
    let mut interrupted = publication(None);
    interrupted.tracks = PosePage::shared(Vec::new()); // next clip has no type-26 track
    interrupted.link_parents.push(PublishedLinkParent {
        object: lycoris_engine::animation_colour::ColourObjectId {
            tree_offset: fss.offset,
            node: 64,
        },
        node_name: name(b"Weapon30"),
        candidates: vec![
            name(b"Bip01 R Hand"),
            name(b"MoveBox"),
            name(b"MissingNode"),
        ],
    });
    let restored_interruption = interrupted.clone();
    let (persistent, _) = ScenePose::from_published(
        &tree,
        fss.offset,
        &PublishedActor::from_pose(&restored_interruption),
    )?;
    assert_eq!(
        persistent.node(64).link_parent,
        Some(1),
        "no-link clip and unresolved later key must retain prior valid MoveBox parent"
    );
    let mut other_tree = restored_interruption.clone();
    other_tree.link_parents[0].object.tree_offset += 4;
    let (unmatched, _) =
        ScenePose::from_published(&tree, fss.offset, &PublishedActor::from_pose(&other_tree))?;
    assert_eq!(unmatched.node(64).link_parent, None);
    let mut wrong_node = restored_interruption.clone();
    wrong_node.link_parents[0].object.node = 1;
    assert!(
        ScenePose::from_published(&tree, fss.offset, &PublishedActor::from_pose(&wrong_node),)
            .is_err(),
        "wrong ordinal must not alias a same-name node"
    );
    let (cycle, _) = ScenePose::from_published(
        &tree,
        fss.offset,
        &PublishedActor::from_pose(&publication(Some(name(b"Weapon30")))),
    )?;
    assert!(
        pose::evaluate_tree_posed(
            &tree,
            fss.offset,
            root,
            ScaleFlagMode::ForceInherit,
            65536,
            &cycle
        )
        .is_err()
    );
    source.validate_revision(&revision)?;
    Ok(())
}
