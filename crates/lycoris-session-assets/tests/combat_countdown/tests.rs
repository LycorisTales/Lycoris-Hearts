//! Original USA file2 opens, seeks, stops and deletes the authored countdown.
//! The declared encounter supplies the original training's TimePassing1800
//! condition; the window commands and motion packages are read from the disc.
use super::{command, start_outcome, step};
use lycoris_core::{DiskIndex, GameBuild, sha256::Sha256};
use lycoris_engine::{
    actors::ActorId,
    combat::{
        countdown::{self, CountdownState, CountdownWindow},
        runtime::BattlePhase,
    },
    model_resources::Key,
    pad::{CROSS, Ps2PadState},
    session::PlaybackSession,
};
use lycoris_formats::kods::Kods;
use lycoris_session_assets::SourceAssets;
use std::{io, path::Path, sync::Arc};

fn original_window_commands() -> io::Result<()> {
    let path = std::env::var("LYCORIS_GAME_PATH").map_err(io::Error::other)?;
    let (mut assets, build, _) = SourceAssets::open(Path::new(&path))?;
    assert_eq!(build, GameBuild::Usa);
    // SourceAssets removes the high-file envelope and returns this inner EVD:
    // disk187.high2/1~0/0, not an invented script or a second event payload.
    let bytes = assets
        .payload(true, 2, 1)?
        .ok_or_else(|| io::Error::other("original battle file2/script1 absent"))?;
    assert_eq!(bytes.len(), 2360);
    assert_eq!(
        Sha256::digest_hex(&bytes),
        "f34da43524795c2d06d238aadc7e34998b07c3dce315bf005f2d1937dea03a91"
    );
    for (offset, header, operand) in [
        (0x3d0usize, 0x8000_011bu32, 0x0001_000fu32), // Start
        (0x3d8, 0x0000_011b, 0x0007_000f),            // SetParameter(null)
        (0x4a4, 0x8000_011b, 0x000b_000f),            // FrameIn when value30 !=0
        (0x4d0, 0x8000_011b, 0x0008_000f),            // Stop after finish flag531
    ] {
        let record = bytes
            .get(offset..offset + 8)
            .ok_or_else(|| io::Error::other("original countdown command truncated"))?;
        assert_eq!(record[..4], header.to_le_bytes());
        assert_eq!(record[4..], operand.to_le_bytes());
    }
    Ok(())
}

fn timed_encounter() -> Arc<[u8]> {
    let mut words = vec![0x0144_5645, 0, 0];
    // Actual low800/script3 declares code4/parameter1800 and battle file2.
    // Keep that native timed-training contract in the ordinary test arena.
    command(&mut words, 0x16, 0, &[241 | (1 << 16), 0, 4, 1800, 2, 0, 0]);
    command(&mut words, 0x17, 1, &[1, 150, 0, 0x10]);
    command(&mut words, 0x17, 1, &[1008, 151, 3 << 16, 0x11]);
    command(&mut words, 0x0a, 6, &[]);
    command(&mut words, 0, 0, &[]);
    words
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>()
        .into()
}

fn check_loaded_actor(session: &PlaybackSession, id: ActorId) -> io::Result<()> {
    let actor = session
        .world()
        .actors
        .get(id)
        .ok_or_else(|| io::Error::other("original countdown actor disappeared"))?;
    assert!(actor.data_attached);
    assert_eq!(actor.file.map(|file| file.disk), Some(DiskIndex(2300)));
    assert_eq!(actor.modelling_selector, Some(1));
    assert_eq!(actor.floor.attribute, 0);
    assert!(!actor.floor.landscape_follow);
    assert_eq!(actor.animation_slot(3), Some(0x1401));
    assert_eq!(actor.animation_slot(7), Some(0x1801));
    let motion = actor
        .anim
        .running()
        .ok_or_else(|| io::Error::other("authored countdown main motion absent"))?;
    assert_eq!(
        (motion.slot, motion.index, motion.behaviour, motion.repeats),
        (3, 1, 1, 0)
    );
    let source = session
        .world()
        .model_resources
        .animation(Key {
            character: 4174,
            selector: 0x1401,
        })
        .and_then(|node| node.file.data.as_ref())
        .ok_or_else(|| io::Error::other("countdown slot3 source absent"))?;
    let table = Kods::parse(source, 0)?;
    let member = table
        .internal_slices()?
        .into_iter()
        .find(|member| member.slot == 2)
        .ok_or_else(|| io::Error::other("countdown main SAF member absent"))?;
    let saf = source
        .get(member.offset..member.offset + member.bytes)
        .ok_or_else(|| io::Error::other("countdown main SAF member truncated"))?;
    assert_eq!(
        Sha256::digest_hex(saf),
        "9fd51c70b6ec44b971e43fec9fe74e45b973a5d187b2cd72710dedc8755397b1"
    );
    let model = session
        .world()
        .model_resources
        .model(Key {
            character: 4174,
            selector: 1,
        })
        .ok_or_else(|| io::Error::other("countdown shared model absent"))?;
    assert_ne!(model.references & 0x7fff_ffff, 0);
    Ok(())
}

#[test]
#[ignore = "requires original USA ISO through LYCORIS_GAME_PATH"]
fn usa_timed_battle_countdown_binds_authored_motion_stops_and_deletes_then_replays()
-> io::Result<()> {
    original_window_commands()?;
    let mut session = start_outcome(timed_encounter(), None, false)?;
    let mut pad = Ps2PadState::default();
    let mut active_id = None;
    let mut active_cut = None;
    let mut source_channels = None;
    let mut countdown_stopped = false;
    let mut retired = false;
    // 1800 unpaused gameplay frames plus ordinary field/battle admission and
    // native ending. Replay is separately accounted by its exact source prefix.
    for run in 0..3600 {
        let previous_remaining = session.interpreter().values.global[countdown::VALUE];
        let previous_active = session
            .world()
            .battle
            .presentation
            .countdown
            .is_some_and(|window| window.state() == CountdownState::Run && !window.stopped());
        let buttons =
            if run % 30 == 0 && matches!(session.world().application.task_readiness(5), 3 | 4) {
                CROSS
            } else {
                0
            };
        step(&mut session, &mut pad, buttons)?;
        if let Some(window) = session.world().battle.presentation.countdown {
            let id = session
                .world()
                .actors
                .find(countdown::CHARACTER, window.variant());
            if window.state() == CountdownState::Run
                && let Some(id) = id
                && session.world().actors.get(id).is_some_and(|actor| {
                    actor.animation.clip.is_some_and(|clip| clip.set == 0x1401)
                        && actor.animation.sub.running().is_some()
                })
            {
                check_loaded_actor(&session, id)?;
                active_id.get_or_insert(id);
                let actor = session.world().actors.get(id).ok_or_else(|| {
                    io::Error::other("countdown actor disappeared during publication")
                })?;
                countdown_stopped |= window.stopped() && actor.animation.halt_flags_90 == 1;
                if previous_active
                    && !window.stopped()
                    && session.world().in_game_pause.last_mask == 0
                    && session
                        .world()
                        .battle
                        .runtime
                        .as_ref()
                        .is_some_and(|runtime| runtime.phase() == BattlePhase::BattleLoop)
                {
                    // Message precedes BattleMain's next value30 write.
                    assert_eq!(
                        actor.anim.counter(),
                        CountdownWindow::frame(previous_remaining)
                    );
                    let lease = session
                        .latest()
                        .ok_or_else(|| io::Error::other("countdown publication absent"))?;
                    let snapshot = lease.snapshot();
                    let published = snapshot
                        .actors
                        .iter()
                        .find(|actor| actor.id == id)
                        .ok_or_else(|| io::Error::other("countdown actor was not published"))?;
                    let clip = published
                        .animation_clip
                        .ok_or_else(|| io::Error::other("published countdown clip absent"))?;
                    assert_eq!(
                        (clip.disk, clip.set, clip.index, clip.slot),
                        (DiskIndex(2300), 0x1401, 1, 3)
                    );
                    assert!(published.visible && published.data_attached);
                    assert_eq!(
                        published.bustup_camera, None,
                        "normal attached-model SubCamera is not an SC2D bustup selector"
                    );
                    let sub = published
                        .sub_animation
                        .ok_or_else(|| io::Error::other("published countdown needle absent"))?;
                    assert!(
                        sub.clip
                            .is_some_and(|clip| clip.set == 0x1801 && clip.index == 1)
                    );
                    assert_eq!(sub.repeats, -1);
                    let pose = snapshot
                        .poses
                        .iter()
                        .find(|pose| pose.actor == id)
                        .ok_or_else(|| io::Error::other("countdown authored node pose absent"))?;
                    assert_eq!(pose.tracks.len(), 40);
                    assert_eq!(
                        (pose.refusals, pose.unbound_channels, pose.truncated),
                        (0, 0, 0)
                    );
                    assert!(pose.tracks.iter().any(|track| {
                        track.name() == b"time_hari"
                            && (track.pose.rotation.is_some()
                                || track.pose.rotation_axis.iter().any(Option::is_some))
                    }));
                    assert!(
                        pose.tracks
                            .iter()
                            .any(|track| track.pose.visibility == Some(1.0))
                    );
                    if active_cut.is_none() {
                        source_channels = Some(*pose.tracks.digest());
                        active_cut = Some((session.tick(), snapshot.digest()));
                    }
                }
            }
        } else if active_id.is_some() {
            retired = true;
            break;
        }
    }
    let id =
        active_id.ok_or_else(|| io::Error::other("original file2 never loaded countdown4174"))?;
    assert!(
        countdown_stopped,
        "original file2 never stopped the loaded countdown after flag531"
    );
    assert!(
        retired,
        "task4 End did not retire the original countdown facade"
    );
    assert!(
        session.world().actors.get(id).is_none(),
        "native End2 must remove the loaded actor through ordinary script/animation/model teardown"
    );
    assert!(
        !session
            .world()
            .messages
            .open_windows
            .contains(&u32::from(countdown::WINDOW))
    );
    assert!(
        session
            .world()
            .model_resources
            .models()
            .iter()
            .filter(|node| node.key.character == 4174)
            .all(|node| node.references & 0x7fff_ffff == 0)
    );
    assert!(
        session
            .world()
            .model_resources
            .animations()
            .iter()
            .filter(|node| node.key.character == 4174)
            .all(|node| node.references & 0x7fff_ffff == 0)
    );
    let retirement_tick = session.tick();
    let retirement_digest = session.last_digest().to_owned();
    let (tick, digest) = active_cut
        .ok_or_else(|| io::Error::other("countdown never published authored source channels"))?;
    let replay = session.seek(tick, |_| false)?;
    assert_eq!(replay.target, tick);
    assert_eq!(replay.digest, digest);
    check_loaded_actor(&session, id)?;
    let lease = session
        .latest()
        .ok_or_else(|| io::Error::other("replayed countdown publication absent"))?;
    let pose = lease
        .snapshot()
        .poses
        .iter()
        .find(|pose| pose.actor == id)
        .ok_or_else(|| io::Error::other("replayed countdown node channels absent"))?;
    assert_eq!(Some(*pose.tracks.digest()), source_channels);
    drop(lease);
    let replay = session.seek(retirement_tick, |_| false)?;
    assert_eq!(replay.digest, retirement_digest);
    assert!(session.world().battle.presentation.countdown.is_none());
    assert!(session.world().actors.get(id).is_none());
    session.close();
    Ok(())
}
