use crate::common;
use common::command;
use common::evd;
use common::header;
use common::selector;

use lycoris_core::{GameBuild, SessionGeneration, Tick};
use lycoris_engine::{
    actors::{ACTOR_SLOTS, ActorStore, CreateOutcome},
    animation_driver::{TRACK_NAME_BYTES, TrackPose},
    checkpoint::{CHECKPOINT_BUDGET_BYTES, CHECKPOINT_INTERVAL, CheckpointLimits},
    history::{HISTORY_BYTES, HISTORY_TICKS, HistoryError, HistoryLimits, TickHistory},
    placement::{self, Attachment, Placement, Vector3},
    session::{
        ActorPosePresentation, ActorPresentation, CameraPresentation, EventEntry, LAYOUT_VERSION,
        MapPresentation, MessagePresentation, PlaybackSession, PreparedEvent, PreparedIdentity,
        PublishedTrack, RUN_ORDER, RunPhase, SessionState, TickRate, TickSnapshot,
    },
    world::PlaybackPolicy,
};
use std::{io, sync::Arc};

use common::FactsAssets as TestAssets;

use common::prepared;

fn session(payload: Vec<u8>) -> io::Result<PlaybackSession> {
    session_with(payload, TestAssets::default(), PlaybackPolicy::default())
}

fn session_with(
    payload: Vec<u8>,
    assets: TestAssets,
    policy: PlaybackPolicy,
) -> io::Result<PlaybackSession> {
    common::session_with(payload, assets, lycoris_core::GameBuild::Debug, policy)
}

fn create(id: u16, variant: u8, modelling: u32) -> Vec<u32> {
    command(0x20, 0x01, &[selector(id, variant), 0x0000_0001, modelling])
}

fn create_bare(id: u16, variant: u8) -> Vec<u32> {
    command(0x20, 0x01, &[selector(id, variant), 0x0000_0000])
}

fn set_position(id: u16, variant: u8, position: [f32; 3]) -> Vec<u32> {
    command(
        0x30,
        0x01 | (4 << 5),
        &[
            selector(id, variant),
            0,
            position[0].to_bits(),
            position[1].to_bits(),
            position[2].to_bits(),
        ],
    )
}

fn find_actor(snapshot: &TickSnapshot, id: u32, variant: u8) -> Option<&ActorPresentation> {
    snapshot
        .actors
        .iter()
        .find(|actor| actor.character == id && actor.variant == variant)
}

// ---------------------------------------------------------------------------
// Run order and rate — plan section 3
// ---------------------------------------------------------------------------

#[test]
fn the_run_order_is_explicit_and_publication_is_last() -> io::Result<()> {
    assert_eq!(
        RUN_ORDER,
        [
            RunPhase::Sync,
            RunPhase::BattleScene,
            RunPhase::EquipmentEffects,
            RunPhase::Script,
            RunPhase::Background,
            RunPhase::Actors,
            RunPhase::Camera,
            RunPhase::PrimitiveAnimation,
            RunPhase::Message,
            RunPhase::Fade,
            RunPhase::Sound,
            RunPhase::ModelResources,
            RunPhase::BattleMain,
            RunPhase::FieldControl,
            RunPhase::Vibration,
            RunPhase::FormationPause,
            RunPhase::BattleVisuals,
            RunPhase::CharacterTails,
            RunPhase::BattleVisualTail,
            RunPhase::Publication,
        ]
    );
    assert_eq!(RUN_ORDER.len(), 20);
    Ok(())
}

/// The established rate: tick N is due at `ceil(N * 1e9 / 60)` active
/// nanoseconds (`docs/fixed_step_runtime.md`). An exact rational, so a long run
/// accumulates no drift.
#[test]
fn the_rate_is_sixty_runs_a_second_with_no_drift() -> io::Result<()> {
    let rate = TickRate::default();
    assert_eq!(rate.numerator, 60);
    assert_eq!(rate.denominator, 1);
    assert_eq!(rate.deadline_nanos(60), 1_000_000_000);
    assert_eq!(rate.deadline_nanos(1), 16_666_667);
    // 216,000 Runs is one hour; the deadline is still exact.
    assert_eq!(rate.deadline_nanos(216_000), 3_600_000_000_000);
    Ok(())
}

/// Every Run executes and every Run publishes exactly one tick, with strictly
/// increasing tick tags. Plan section 3: "Execute every engine Run"; plan
/// section 6 requires duplicates and skips to be reportable, which is only
/// meaningful if the producer never coalesces.
#[test]
fn every_run_publishes_exactly_one_increasing_tick() -> io::Result<()> {
    let mut words = Vec::new();
    for _ in 0..40 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0x00, 0, &[]));
    let mut session = session(evd(&{
        let mut all = vec![0, 0];
        all.extend(words);
        all
    }))?;
    let outcomes = session.advance(40)?;
    assert_eq!(outcomes.len(), 40);
    for (index, outcome) in outcomes.iter().enumerate() {
        assert_eq!(outcome.tick.0, index as u64 + 1);
        assert!(outcome.publication_refused.is_none());
    }
    assert_eq!(session.history().stats().appended, 40);
    Ok(())
}

#[test]
fn audio_survives_a_picture_history_refusal() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(command(0x0f, 0, &[]));
    words.extend(command(0x71, 0, &[]));
    words.extend(command(0x0f, 0, &[]));
    let mut options = common::session_options();
    options.history.ticks = 1;
    let mut session = PlaybackSession::start(
        prepared(evd(&words)),
        Box::new(TestAssets::default()),
        options,
    )?;
    session.run()?;
    let held = session
        .latest()
        .ok_or_else(|| io::Error::other("first picture missing"))?;
    let outcome = session.run()?;
    assert!(outcome.publication_refused.is_some());
    assert_eq!(held.snapshot().audio.tick, 1);
    assert_eq!(outcome.audio.tick, 2);
    assert!(!outcome.audio.requests.is_empty());
    assert!(
        outcome
            .audio
            .requests
            .iter()
            .all(|request| request.tick == 2)
    );
    Ok(())
}

#[test]
fn the_game_speed_multiplier_reaches_the_published_sync() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(command(0x1d, 0, &[0.5f32.to_bits()]));
    words.extend(command(0x0f, 0, &[]));
    words.extend(command(0x00, 0, &[]));
    let mut session = session(evd(&words))?;
    let first = session.run()?;
    let second = session.run()?;
    let snapshot = session
        .history()
        .peek(second.tick)
        .ok_or_else(|| io::Error::other("the second tick was not retained"))?;
    assert_eq!(first.tick.0, 1);
    assert!((snapshot.sync - 0.5).abs() < f32::EPSILON);
    Ok(())
}

// ---------------------------------------------------------------------------
// Bounded history and leases — plan section 3
// ---------------------------------------------------------------------------

fn snapshot(tick: u64, actors: usize) -> TickSnapshot {
    TickSnapshot {
        global_visual: Default::default(),
        background_query: Default::default(),
        tick: Tick(tick),
        generation: SessionGeneration(1),
        sync: 1.0,
        actors: (0..actors)
            .map(|index| ActorPresentation {
                object_registration: 0,
                shadows: Default::default(),
                id: lycoris_engine::actors::ActorId {
                    index: index as u16,
                    generation: 1,
                },
                character: index as u32 + 1,
                variant: 0,
                file: None,
                modelling_selector: None,
                placement: Placement::default(),
                rotate_target: None,
                visible: true,
                camera_alpha: 1.0,
                node_visibility: Vec::new(),
                node_scales: Vec::new(),
                data_attached: true,
                animation_counter: 0.0,
                animation_blend: 0.0,
                animation_index: None,
                animation_serial: 0,
                animation_clip: None,
                animation_switches: 0,
                animation_blends: 0,
                animation_parked: 0,
                sub_animation: None,
                root_delta: [0.0; 3],
                parent: None,
                eye_uv: None,
                head_look: lycoris_engine::session::HeadLookPresentation {
                    flags: 0,
                    raw: [0.0; 2],
                    target: [0.0; 2],
                    current: [0.0; 2],
                    counters: [15.0; 2],
                    duration: 0.0,
                    gaze: [0.0; 2],
                    joints: 0,
                    chain: None,
                    copied_chain: None,
                },
                move_state: 0,
                move_index: -1,
                move_remaining: 0.0,
                floor_follow: false,
                collision_attribute: 0,
                floor_height: -1.0e7,
                dynamics_managers: 0,
                dynamics_joints: 0,
                dynamics_overrides: 0,
                dynamics_applied: 0,
                face: lycoris_engine::actors::FaceState::default(),
                palette_morph: lycoris_formats::palette_morph::LiveParameters::default(),
                colour_rate: [1.0; 4],
                node_colour_rates: Vec::new(),
                node_palette_morphs: Vec::new(),
                texture_modifiers: Vec::new(),
                bustup_camera: None,
                clone_of: None,
                scissor: None,
                fog: true,
            })
            .collect(),
        poses: Vec::new(),
        camera: CameraPresentation {
            position: Vector3::ZERO,
            target: Vector3::ZERO,
            fov: 0.0,
            selected: None,
            widescreen: false,
            rail_busy: false,
        },
        camera_frame: None,
        debug_text: lycoris_engine::debug_text::DebugTextState::default(),
        in_game_pause: None,
        #[cfg(feature = "step2-debug")]
        debug_menu: None,
        #[cfg(feature = "step2-debug")]
        debug_free_camera: None,
        message: lycoris_engine::message::TalkRuntime::default().snapshot(tick),
        face: lycoris_engine::face::FacePublication::default(),
        camp_menu: None,
        camp_presentation: None,
        messages: MessagePresentation {
            open_windows: Vec::new(),
            unresolved_commands: 0,
        },
        map: MapPresentation {
            renderer_constructor_flags_59d: None,
            object_registration: 0,
            background_owner: None,
            root_position_before_animation: None,
            environment_phases: None,
            object_display: Vec::new(),
            object_rates: Vec::new(),
            focus: lycoris_engine::depth_of_field::FocusDepthState::off(),
            visibility: Default::default(),
            landscape_visibility: Default::default(),
            animation: lycoris_engine::world::map_animation::MapAnimationClock::default(),
            object_animation: Default::default(),
            displayed: None,
            transition: None,
            slots: [(0, 0); 4],
            clock: lycoris_engine::world::clock::WorldClock::default(),

            colour_rate: [1.0; 4],
            environment_colour: None,
            ambient: None,
            environment_colour_animation_active: false,
            field_landscape_digest: None,
        },
        fade: [None; 3],
        dissolve: None,
        battle_in: None,
        myopia: None,
        battle_windows: None,
        script_sprites: Vec::new(),
        particles: lycoris_engine::session::ParticlePresentation::default(),
        sprites: Vec::new(),
        tails: Vec::new(),
        particle_map: None,
        particle_actors: Vec::new(),
        active_slots: vec![0],
        script_files: Default::default(),
        script_file_ready_tick: 0,
        commands: 0,
        audio: lycoris_engine::world::AudioPublication {
            tick,
            generation: 1,
            sync: 1.0,
            requests: Vec::new(),
            camp_settings_opening_order: None,
            pause: Default::default(),
            state: lycoris_engine::world::AudioState::default(),
            bgm_dispatch: Default::default(),
        },
    }
}

#[test]
fn map_environment_colour_and_animation_owner_are_digest_state() {
    let base = snapshot(1, 0);
    let mut installed = base.clone();
    installed.map.environment_colour = Some(0);
    assert_ne!(base.digest(), installed.digest());
    let mut cave = installed.clone();
    cave.map.environment_colour = Some(0x101617);
    assert_ne!(installed.digest(), cave.digest());
    let mut scripted = cave.clone();
    scripted.map.environment_colour_animation_active = true;
    assert_ne!(cave.digest(), scripted.digest());
}

#[test]
fn event_file_resource_and_pending_request_are_digest_state() {
    let base = snapshot(1, 0);
    let mut seeded = base.clone();
    seeded.script_files.seed(Some(800));
    assert_ne!(base.digest(), seeded.digest());
    let mut pending = seeded.clone();
    pending.script_files.request(416);
    assert_ne!(seeded.digest(), pending.digest());
    let mut loading = pending.clone();
    loading.script_file_ready_tick = u64::MAX;
    assert_ne!(pending.digest(), loading.digest());
}

/// Plan section 3: "Cap tick history at 240 ticks and 128 MiB." Both are the
/// defaults, and the cap is enforced by recycling the oldest entry, not by
/// refusing the producer.
#[test]
fn the_history_caps_at_two_hundred_and_forty_ticks() -> io::Result<()> {
    assert_eq!(HISTORY_TICKS, 240);
    assert_eq!(HISTORY_BYTES, 128 * 1024 * 1024);
    let mut history = TickHistory::new(HistoryLimits::default());
    for tick in 1..=400 {
        history.append(snapshot(tick, 1)).map_err(io::Error::from)?;
    }
    assert_eq!(history.len(), 240);
    assert_eq!(history.oldest_tick(), Some(Tick(161)));
    assert_eq!(history.newest_tick(), Some(Tick(400)));
    assert_eq!(history.stats().peak_entries, 240);
    assert_eq!(history.stats().evicted, 160);
    Ok(())
}

/// The byte ceiling evicts as well, and a snapshot larger than the whole budget
/// is refused explicitly rather than admitted by emptying the ring.
#[test]
fn the_history_caps_on_bytes_and_refuses_an_oversized_snapshot() -> io::Result<()> {
    let limits = HistoryLimits {
        ticks: 240,
        bytes: snapshot(1, 4).bytes() * 3,
    };
    let mut history = TickHistory::new(limits);
    for tick in 1..=10 {
        history.append(snapshot(tick, 4)).map_err(io::Error::from)?;
    }
    assert!(history.len() <= 3);
    assert!(history.retained_bytes() <= limits.bytes);
    let error = history.append(snapshot(11, 4096)).err();
    assert!(matches!(error, Some(HistoryError::TooLarge { .. })));
    assert_eq!(history.stats().refused_too_large, 1);
    Ok(())
}

/// The same snapshot with a published pose on every actor: `tracks` rows of
/// [`PublishedTrack`], which is what a sampled actor actually costs the ring
/// once the animation stage is running.
fn posed_snapshot(tick: u64, actors: usize, tracks: usize) -> TickSnapshot {
    let mut out = snapshot(tick, actors);
    out.poses = (0..actors)
        .map(|index| ActorPosePresentation {
            actor: lycoris_engine::actors::ActorId {
                index: index as u16,
                generation: 1,
            },
            clip: None,
            frame: 0.0,
            blend: 0.0,
            refusals: 0,
            blended_channels: 0,
            unbound_channels: 0,
            cut_channels: 0,
            link_parents: Vec::new(),
            target_rolls: Vec::new(),
            tracks: lycoris_engine::session::PosePage::shared(
                (0..tracks)
                    .map(|_| PublishedTrack {
                        name: [0; TRACK_NAME_BYTES],
                        pose: TrackPose::default(),
                    })
                    .collect(),
            ),
            billboards: Vec::new(),
            object_colours: None,
            dynamics: Vec::new(),
            truncated: 0,
        })
        .collect();
    out
}

/// `playback-session.md` section 8 open item (d), the history's half: an entry
/// costs the published snapshot — pose rows included, which on a real cutscene
/// are most of it — **plus what the ring itself owns for that entry**, the
/// deque element and the two `Arc` allocations behind the snapshot and the
/// lease counter. A cap set at three entries measured that way holds exactly
/// three, evicts on every append past it, and never exceeds its own budget.
#[test]
fn the_history_evicts_at_the_cap_with_the_pose_rows_counted() -> io::Result<()> {
    let bare = snapshot(1, 2);
    let posed = posed_snapshot(1, 2, 80);
    let pose_row_bytes = posed
        .poses
        .iter()
        .map(|pose| pose.tracks.len())
        .sum::<usize>()
        * std::mem::size_of::<PublishedTrack>();
    assert!(
        posed.bytes() >= bare.bytes() + pose_row_bytes,
        "every published pose row is charged independently of fixed snapshot owners"
    );

    // Measure one entry the way `TickHistory` charges it, rather than assuming
    // the snapshot figure is the whole cost.
    let mut probe = TickHistory::new(HistoryLimits {
        ticks: 240,
        bytes: HISTORY_BYTES,
    });
    probe
        .append(posed_snapshot(1, 2, 80))
        .map_err(io::Error::from)?;
    let per_entry = probe.retained_bytes();
    assert!(
        per_entry > posed.bytes(),
        "the ring's own per-entry overhead is inside the figure"
    );

    let limits = HistoryLimits {
        ticks: 240,
        bytes: per_entry * 3,
    };
    let mut history = TickHistory::new(limits);
    for tick in 1..=8 {
        history
            .append(posed_snapshot(tick, 2, 80))
            .map_err(io::Error::from)?;
    }
    assert_eq!(
        history.len(),
        3,
        "the byte cap, not the tick cap, bounds it"
    );
    assert_eq!(history.oldest_tick(), Some(Tick(6)));
    assert_eq!(history.newest_tick(), Some(Tick(8)));
    assert_eq!(history.stats().evicted, 5);
    assert_eq!(history.retained_bytes(), limits.bytes);
    assert!(history.stats().peak_bytes <= limits.bytes);
    Ok(())
}

/// "Never overwrite leased state." A leased entry stops the eviction walk and
/// the append is refused with a reportable error, which is backpressure on the
/// reader — the producer's Run still happened.
#[test]
fn a_leased_entry_is_never_recycled() -> io::Result<()> {
    let limits = HistoryLimits {
        ticks: 3,
        bytes: HISTORY_BYTES,
    };
    let mut history = TickHistory::new(limits);
    for tick in 1..=3 {
        history.append(snapshot(tick, 1)).map_err(io::Error::from)?;
    }
    let lease = history
        .acquire(Tick(1))
        .ok_or_else(|| io::Error::other("tick 1 was not retained"))?;
    assert_eq!(lease.tick(), Tick(1));
    assert_eq!(history.leases_outstanding(), 1);
    let refused = history.append(snapshot(4, 1)).err();
    assert!(matches!(refused, Some(HistoryError::Leased { tick: 1 })));
    assert_eq!(history.stats().refused_leased, 1);
    // The leased bytes are still readable and still say what they said.
    assert_eq!(lease.snapshot().tick, Tick(1));
    assert_eq!(lease.snapshot().actors.len(), 1);
    // Dropping the lease releases the entry and the same append now succeeds.
    drop(lease);
    assert_eq!(history.leases_outstanding(), 0);
    history.append(snapshot(4, 1)).map_err(io::Error::from)?;
    assert_eq!(history.newest_tick(), Some(Tick(4)));
    Ok(())
}

/// Ticks must strictly increase, a closed history refuses appends but keeps
/// leases readable, and retiring a timeline releases the ring without
/// invalidating a reader's bytes.
#[test]
fn the_history_state_machine_rejects_order_and_survives_close() -> io::Result<()> {
    let mut history = TickHistory::new(HistoryLimits::default());
    history.append(snapshot(5, 1)).map_err(io::Error::from)?;
    let out_of_order = history.append(snapshot(5, 1)).err();
    assert!(matches!(
        out_of_order,
        Some(HistoryError::Order {
            newest: 5,
            offered: 5
        })
    ));
    assert!(history.append(snapshot(4, 1)).is_err());
    history.append(snapshot(6, 1)).map_err(io::Error::from)?;
    let lease = history
        .acquire_latest()
        .ok_or_else(|| io::Error::other("nothing to lease"))?;
    // Retiring the timeline drops the ring but not the reader's bytes.
    history.retire();
    assert!(history.is_empty());
    assert_eq!(lease.snapshot().tick, Tick(6));
    // A retired timeline may republish from any tick.
    history.append(snapshot(1, 1)).map_err(io::Error::from)?;
    history.close();
    assert!(matches!(
        history.append(snapshot(2, 1)).err(),
        Some(HistoryError::Closed)
    ));
    assert_eq!(lease.snapshot().actors.len(), 1);
    Ok(())
}

/// Presentation selects the newest eligible picture from the audio timeline,
/// never a future tick.
#[test]
fn selection_never_returns_a_future_tick() -> io::Result<()> {
    let mut history = TickHistory::new(HistoryLimits::default());
    for tick in [2u64, 4, 6, 8] {
        history.append(snapshot(tick, 1)).map_err(io::Error::from)?;
    }
    let lease = history
        .acquire_at_or_before(Tick(7))
        .ok_or_else(|| io::Error::other("nothing at or before tick 7"))?;
    assert_eq!(lease.tick(), Tick(6));
    assert!(history.acquire_at_or_before(Tick(1)).is_none());
    Ok(())
}

// ---------------------------------------------------------------------------
// Checkpoints and seeking — plan section 3
// ---------------------------------------------------------------------------

/// A synthetic script that keeps changing world state for 260 Runs: it creates
/// three characters, then walks one of them and toggles the visibility of
/// another, one command per Run.
fn seeking_script() -> Vec<u8> {
    let mut words = vec![0, 0];
    words.extend(create(2, 0, 0x0000_0001));
    words.extend(create(10, 0, 0x0000_0001));
    words.extend(create(1061, 0, 0x0000_0001));
    for step in 0..250u32 {
        let x = step as f32 * 3.0;
        words.extend(set_position(2, 0, [x, 0.0, -x]));
        if step % 3 == 0 {
            // Argument bit 7 hides, bit 7 clear shows.
            let hide = if step % 6 == 0 { 0x80 } else { 0x00 };
            words.extend(command(0x22, 0x01 | hide, &[selector(10, 0)]));
        }
    }
    words.extend(command(0x00, 0, &[]));
    evd(&words)
}

/// A portable transcript reconstructs a cold session at the exact saved digest,
/// including boundary-latched controls, and leaves held-pad state ready for
/// deterministic continuation after the load completes.
#[test]
fn replay_transcript_reconstructs_and_continues_a_cold_session() -> io::Result<()> {
    use lycoris_engine::{
        message::WindowInput,
        movie::MovieInput,
        pad::{Ps2PadState, RIGHT},
    };

    let mut original = session(seeking_script())?;
    assert!(original.set_config_event_flag(8000, true));
    let held_right = Ps2PadState {
        connected: true,
        held: RIGHT,
        pressed: RIGHT,
        sticks: [220, 128, 128, 128],
        ..Ps2PadState::default()
    };
    for run in 1..=48 {
        if run == 3 {
            original.set_pad_state(held_right);
        }
        if run == 8 {
            original.set_wide_display(true);
        }
        if run == 12 {
            original.push_window_input(WindowInput::Down);
        }
        if run == 17 {
            original.set_movie_input(MovieInput::new(lycoris_engine::movie::PAD_START));
        }
        original.run()?;
    }
    let transcript = original.export_replay_transcript();
    let saved_digest = original.last_digest().to_owned();

    let mut restored = session(seeking_script())?;
    restored.install_replay_transcript(transcript)?;
    while restored.replay_transcript_target().is_some() {
        restored.replay_transcript_step()?;
    }
    assert_eq!(restored.last_digest(), saved_digest);
    assert!(restored.interpreter().flags.get(8000));

    // Both sessions continue from the same held sample. A fresh edge on the
    // next boundary must therefore be derived from the same previous buttons.
    let changed = Ps2PadState {
        connected: true,
        held: RIGHT,
        pressed: 0,
        released: 0,
        sticks: [220, 128, 128, 128],
        ..Ps2PadState::default()
    };
    original.set_pad_state(changed);
    restored.set_pad_state(changed);
    original.set_wide_display(false);
    restored.set_wide_display(false);
    assert_eq!(original.run()?.digest, restored.run()?.digest);
    assert_eq!(original.run()?.digest, restored.run()?.digest);
    Ok(())
}

/// Transcript Runs short of the target skip the digest nothing reads. The
/// checkpoint tick and the target still produce the uninterrupted digests, and
/// a later seek through the replayed checkpoint lands on the same picture.
#[test]
fn replay_transcript_skips_unread_digests_but_not_checkpoints_or_the_target() -> io::Result<()> {
    let mut original = session(seeking_script())?;
    let mut digests = Vec::new();
    for _ in 0..130 {
        digests.push(original.run()?.digest);
    }
    let transcript = original.export_replay_transcript();

    let mut restored = session(seeking_script())?;
    restored.install_replay_transcript(transcript)?;
    restored.skip_unread_replay_digests(true);
    while restored.replay_transcript_target().is_some() {
        let outcome = restored.replay_transcript_step()?;
        let expected = match outcome.tick.0 {
            120 | 130 => digests[outcome.tick.0 as usize - 1].as_str(),
            _ => "",
        };
        assert_eq!(outcome.digest, expected, "tick {}", outcome.tick.0);
    }
    assert_eq!(restored.last_digest(), digests[129]);
    assert_eq!(restored.seek(Tick(125), |_| false)?.digest, digests[124]);
    Ok(())
}

/// A backward seek must retain future control samples, including a sample on
/// its published destination tick. Replaying then crossing later checkpoints
/// must recover the original continuous pad rather than the last host value.
#[test]
fn seeks_preserve_future_continuous_pad_until_a_new_host_branch() -> io::Result<()> {
    use lycoris_engine::pad::{DOWN, LEFT, Ps2PadState, RIGHT, UP};
    let pad = |held| Ps2PadState {
        connected: true,
        held,
        pressed: held,
        ..Ps2PadState::default()
    };
    let mut seeking = session(seeking_script())?;
    let mut expected = std::collections::BTreeMap::new();
    for tick in 1..=300 {
        if tick == 3 {
            seeking.set_pad_state(pad(UP));
        }
        if tick == 130 {
            seeking.set_pad_state(pad(DOWN));
        }
        if tick == 250 {
            seeking.set_pad_state(pad(RIGHT));
        }
        let outcome = seeking.run()?;
        expected.insert(tick, outcome.digest);
    }
    for target in [130, 270, 0, 270, 2, 270] {
        let report = seeking.seek(Tick(target), |_| false)?;
        if target != 0 {
            assert_eq!(report.digest, expected[&target]);
        }
        if target == 270 {
            assert_eq!(seeking.world().pad.held & RIGHT, RIGHT);
        }
    }
    let transcript = seeking.export_replay_transcript();
    assert!(
        transcript
            .boundaries
            .iter()
            .any(|record| record.tick == 250 && record.pad.is_some_and(|p| p.held == RIGHT))
    );
    seeking.seek(Tick(130), |_| false)?;
    let bytes_before_branch = seeking.checkpoints().retained_bytes();
    assert!(seeking.checkpoints().ticks().iter().any(|tick| *tick > 130));
    seeking.set_pad_state(pad(LEFT));
    seeking.run()?;
    assert!(
        seeking
            .checkpoints()
            .ticks()
            .iter()
            .all(|tick| *tick <= 131)
    );
    assert!(seeking.checkpoints().retained_bytes() < bytes_before_branch);
    seeking.seek(Tick(270), |_| false)?;
    assert_eq!(seeking.world().pad.held & LEFT, LEFT);
    assert_eq!(seeking.world().pad.held & RIGHT, 0);
    let branched = seeking.export_replay_transcript();
    assert!(!branched.boundaries.iter().any(|record| record.tick == 250));
    assert!(
        branched
            .boundaries
            .iter()
            .any(|record| record.tick == 131 && record.pad.is_some_and(|p| p.held == LEFT))
    );
    Ok(())
}

/// Plan section 3: checkpoints every 120 ticks under a separate 256 MiB budget,
/// with the initial state retained.
#[test]
fn checkpoints_are_captured_every_hundred_and_twenty_ticks() -> io::Result<()> {
    assert_eq!(CHECKPOINT_INTERVAL, 120);
    assert_eq!(CHECKPOINT_BUDGET_BYTES, 256 * 1024 * 1024);
    let mut session = session(seeking_script())?;
    session.advance(300)?;
    assert_eq!(session.checkpoints().ticks(), vec![0, 120, 240]);
    assert!(session.checkpoints().initial().is_some());
    assert!(session.checkpoints().retained_bytes() < CHECKPOINT_BUDGET_BYTES);
    assert_eq!(session.checkpoints().limits().interval, CHECKPOINT_INTERVAL);
    Ok(())
}

/// "Verify that seeking to a tick produces the same state and picture as
/// uninterrupted playback." The digest covers every published field, so an
/// equal digest is an equal published state.
#[test]
fn seeking_reproduces_uninterrupted_execution() -> io::Result<()> {
    let mut straight = session(seeking_script())?;
    let outcomes = straight.advance(260)?;
    let expected: Vec<(u64, String)> = outcomes
        .iter()
        .map(|outcome| (outcome.tick.0, outcome.digest.clone()))
        .collect();

    let mut seeking = session(seeking_script())?;
    seeking.advance(260)?;
    for target in [125u64, 180, 240, 259] {
        let report = seeking.seek(Tick(target), |_| false)?;
        let want = expected
            .iter()
            .find(|(tick, _)| *tick == target)
            .map(|(_, digest)| digest.clone())
            .ok_or_else(|| io::Error::other("the straight run never reached the target"))?;
        assert_eq!(report.target, Tick(target), "landed on the wrong tick");
        assert_eq!(report.digest, want, "seek to {target} diverged");
        // The nearest retained checkpoint at or before the target was used.
        assert!(report.from.0 <= target);
        assert!(report.from.0 == 0 || report.from.0 % 120 == 0);
    }
    Ok(())
}

/// A positive seek that lands exactly on a checkpoint starts strictly before
/// it and regenerates the destination's real snapshot. Returning only the
/// stored digest would leave the retired history without a picture to lease.
#[test]
fn seeking_to_a_checkpoint_tick_republishes_the_real_target_picture() -> io::Result<()> {
    let mut straight = session(seeking_script())?;
    let outcomes = straight.advance(260)?;
    let want = outcomes
        .iter()
        .find(|outcome| outcome.tick.0 == 120)
        .map(|outcome| outcome.digest.clone())
        .ok_or_else(|| io::Error::other("tick 120 was never run"))?;
    let expected = straight
        .history()
        .peek(Tick(120))
        .cloned()
        .ok_or_else(|| io::Error::other("tick 120 has no uninterrupted picture"))?;
    let mut seeking = session(seeking_script())?;
    seeking.advance(260)?;
    let report = seeking.seek(Tick(120), |_| false)?;
    assert_eq!(report.replayed, 120);
    assert_eq!(report.from, Tick(0));
    assert_eq!(report.digest, want);
    let actual = seeking
        .history()
        .peek(Tick(120))
        .ok_or_else(|| io::Error::other("the exact seek published no target picture"))?;
    assert_eq!(actual, &expected);
    assert_eq!(
        seeking
            .interpreter()
            .signal_digest(seeking.world().seeded_digest(actual.digest())),
        report.digest
    );
    Ok(())
}

/// Entry-time flags and display settings are installed after session
/// construction. Tick zero must restore that final entry state, publish one
/// zero-sync picture with the live slot list, and advance no simulation Run.
#[test]
fn seeking_zero_restores_entry_settings_and_publishes_a_zero_sync_picture() -> io::Result<()> {
    let mut session = session(seeking_script())?;
    assert!(session.set_config_event_flag(8000, true));
    session.set_wide_display(true);
    session.advance(130)?;

    let report = session.seek(Tick(0), |_| false)?;
    assert_eq!(report.target, Tick(0));
    assert_eq!(report.from, Tick(0));
    assert_eq!(report.replayed, 0);
    assert!(session.interpreter().flags.get(8000));
    let snapshot = session
        .history()
        .peek(Tick(0))
        .ok_or_else(|| io::Error::other("seek zero published no initial picture"))?;
    assert_eq!(snapshot.tick, Tick(0));
    assert_eq!(snapshot.sync, 0.0);
    assert_eq!(snapshot.generation, session.generation());
    assert!(session.world().display_option().widescreen());

    assert!(snapshot.camera_frame.is_none());
    assert!(!snapshot.camera.widescreen);
    assert_eq!(snapshot.active_slots, session.interpreter().active_slots());
    assert_eq!(snapshot.commands, 0);
    assert_eq!(
        session
            .interpreter()
            .signal_digest(session.world().seeded_digest(snapshot.digest())),
        report.digest
    );
    Ok(())
}

/// A long seek is cancellable, and a cancelled seek is an error rather than a
/// silently truncated one.
#[test]
fn a_seek_can_be_cancelled() -> io::Result<()> {
    let mut session = session(seeking_script())?;
    session.advance(260)?;
    let before = session.history().peek(session.tick()).cloned();
    let ticks = session.history().ticks().collect::<Vec<_>>();
    let error = session.seek(Tick(250), |tick| tick > 130).err();
    let error = error.ok_or_else(|| io::Error::other("the cancel was ignored"))?;
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    assert!(matches!(session.state(), SessionState::Running));
    assert_eq!(session.tick(), Tick(260));
    assert_eq!(session.history().ticks().collect::<Vec<_>>(), ticks);
    assert_eq!(session.history().peek(Tick(260)), before.as_ref());
    Ok(())
}

/// A request beyond the event clamps to the real terminal Run. That silent
/// Run is the only replay Run retained because no later destination Run exists;
/// its picture and digest must equal uninterrupted completion.
#[test]
fn seeking_past_completion_returns_the_real_terminal_picture() -> io::Result<()> {
    let mut straight = session(seeking_script())?;
    let outcomes = straight.advance(500)?;
    let terminal = outcomes
        .last()
        .ok_or_else(|| io::Error::other("the uninterrupted event ran no ticks"))?;
    assert!(terminal.finished);
    let terminal_tick = terminal.tick;
    let terminal_digest = terminal.digest.clone();
    let terminal_picture = straight
        .history()
        .peek(terminal_tick)
        .cloned()
        .ok_or_else(|| io::Error::other("uninterrupted completion has no picture"))?;

    let mut seeking = session(seeking_script())?;
    seeking.advance(500)?;
    let report = seeking.seek(Tick(1_000), |_| false)?;
    assert_eq!(report.target, terminal_tick);
    assert_eq!(report.digest, terminal_digest);
    assert!(matches!(seeking.state(), SessionState::Completed));
    let actual = seeking
        .history()
        .peek(terminal_tick)
        .ok_or_else(|| io::Error::other("terminal seek retained no endpoint picture"))?;
    assert_eq!(actual, &terminal_picture);
    assert_eq!(
        seeking
            .interpreter()
            .signal_digest(seeking.world().seeded_digest(actual.digest())),
        report.digest
    );
    assert_eq!(
        seeking.history().ticks().collect::<Vec<_>>(),
        [terminal_tick]
    );
    Ok(())
}

/// A retired generation invalidates queued work without touching a reader: the
/// lease keeps its bytes and its old generation, and the session's generation
/// has moved on.
#[test]
fn invalidation_bumps_the_generation_and_leaves_leases_readable() -> io::Result<()> {
    let mut session = session(seeking_script())?;
    session.advance(10)?;
    let lease = session
        .latest()
        .ok_or_else(|| io::Error::other("nothing published"))?;
    let before = session.generation();
    session.invalidate();
    assert_ne!(session.generation(), before);
    assert_eq!(lease.generation(), before);
    assert_eq!(lease.snapshot().tick, Tick(10));
    Ok(())
}

#[test]
fn command_20_creates_a_character_and_publishes_the_handle() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create(1061, 3, 0x0000_0001));
    words.extend(command(0x00, 0, &[]));
    let mut session = session(evd(&words))?;
    let outcome = session.run()?;
    let snapshot = session
        .history()
        .peek(outcome.tick)
        .ok_or_else(|| io::Error::other("nothing published"))?;
    let actor = find_actor(snapshot, 1061, 3)
        .ok_or_else(|| io::Error::other("the character was not created"))?;
    // Character 1061 is in group 1: disk = 1511 + (1061 - 1000) = 1572.
    assert_eq!(actor.file.map(|disk| disk.0), Some(1572));
    assert!(
        !actor.data_attached,
        "opcode 0x20 passes attach=0; character run only calls attach data for pending bit 0x0800"
    );

    assert_eq!(session.stats().actors_created, 2);
    assert!(
        find_actor(snapshot, 1, 0).is_some(),
        "the hero is live from entry"
    );
    // Event value 17 carries (variant << 16) | id.
    let handle = session
        .interpreter()
        .values
        .global
        .get(17)
        .copied()
        .unwrap_or(0);
    assert_eq!(handle, (3u32 << 16) | 1061);
    Ok(())
}

#[test]
fn command_20_event_value_17_is_visible_to_the_next_command() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend([
        header(0x20, 2, 0x01, true),
        selector(1061, 3),
        0,
        // Command_14: global event value 20 <- global event value 17.
        header(0x14, 3, 0, false),
        0x0110,
        20,
        17,
    ]);
    let mut session = session(evd(&words))?;
    session.run()?;
    assert_eq!(session.interpreter().values.global[20], (3u32 << 16) | 1061);
    assert!(session.world().pending_event_value_17.is_none());
    Ok(())
}

#[test]
fn command_20_variant_writeback_targets_the_originating_local() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend([
        header(0x20, 2, 0x01, true),
        selector(1061, 200),
        0,
        // Command_14: global event value 21 <- local event value 1009.
        header(0x14, 3, 0, false),
        0x0110,
        21,
        1009,
    ]);
    let mut session = session(evd(&words))?;
    session.run()?;
    assert_eq!(session.interpreter().values.global[21], 10 << 24);
    Ok(())
}

#[test]
fn command_12_clock_write_is_immediate_and_slot_qualified() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend([
        // Mode 0: set clock 0 to day 0, 01:00:00.00.
        header(0x12, 1, 0b0000_0001, true),
        1 << 18,
        // low bits 1 select clock 0; mode bits 01 write clock -> event value.
        header(0x12, 1, 0b0000_0101, true),
        1008,
        // global event value 22 <- local event value 1008.
        header(0x14, 3, 0, false),
        0x0110,
        22,
        1008,
    ]);
    let mut session = session(evd(&words))?;
    session.run()?;
    assert_eq!(session.interpreter().values.global[22], 60 * 60 * 60);
    assert!(session.world().pending_event_values.is_empty());
    Ok(())
}

#[test]
fn current_character_abstraction_creates_and_places_the_policy_character() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create_bare(0x26AC, 0));
    words.extend(set_position(0x26AC, 0, [11.0, 22.0, 33.0]));
    words.extend(command(0x00, 0, &[]));
    let policy = PlaybackPolicy {
        current_character: 3,
        ..PlaybackPolicy::default()
    };
    let mut session = session_with(evd(&words), TestAssets::default(), policy)?;
    session.advance(2)?;
    let snapshot = session
        .history()
        .peek(Tick(2))
        .ok_or_else(|| io::Error::other("nothing published"))?;
    let actor = find_actor(snapshot, 3, 0)
        .ok_or_else(|| io::Error::other("resolved current character was not created"))?;
    assert_eq!(actor.placement.position, Vector3::new(11.0, 22.0, 33.0));
    assert!(find_actor(snapshot, 0x26AC, 0).is_none());
    assert!(
        !session
            .diagnostics()
            .iter()
            .any(|event| event.code == "script.abstraction.unresolved")
    );
    Ok(())
}

#[test]
fn command_30_places_a_character_from_its_inline_vector() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create(2, 0, 0x0000_0001));
    words.extend(set_position(2, 0, [-2195.0, 1031.0, -4048.0]));
    words.extend(command(0x00, 0, &[]));
    let mut session = session(evd(&words))?;
    session.advance(2)?;
    let snapshot = session
        .history()
        .peek(Tick(2))
        .ok_or_else(|| io::Error::other("nothing published"))?;
    let actor = find_actor(snapshot, 2, 0).ok_or_else(|| io::Error::other("no actor"))?;
    assert_eq!(actor.placement.position.x.to_bits(), (-2195.0f32).to_bits());
    assert_eq!(actor.placement.position.y.to_bits(), 1031.0f32.to_bits());
    assert_eq!(actor.placement.position.z.to_bits(), (-4048.0f32).to_bits());
    Ok(())
}

#[test]
fn the_stand_position_source_needs_the_displayed_maps_table() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create(2, 0, 0x0000_0001));
    // Source code 3 is the stand-position arm.
    words.extend(command(0x30, 0x01 | (3 << 5), &[selector(2, 0), 0, 7]));
    words.extend(command(0x00, 0, &[]));
    let mut session = session(evd(&words))?;
    session.advance(2)?;
    let snapshot = session
        .history()
        .peek(Tick(2))
        .ok_or_else(|| io::Error::other("nothing published"))?;
    let actor = find_actor(snapshot, 2, 0).ok_or_else(|| io::Error::other("no actor"))?;
    assert_eq!(actor.placement.position, Vector3::ZERO);
    assert!(
        session
            .diagnostics()
            .iter()
            .any(|event| event.code == "session.placement.stand_no_map")
    );
    Ok(())
}

#[test]
fn command_e0_without_field_class_two_is_a_completed_no_op() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(command(0xe0, 0x01, &[selector(1061, 0), 42]));
    // NULL class2 skips Attach entirely, including its flag-zero guard.
    words.extend(command(0xe0, 0x01, &[selector(1062, 0), 0]));
    words.extend(command(0x00, 0, &[]));
    let mut session = session(evd(&words))?;
    session.advance(2)?;
    assert!(session.world().chara_put.is_empty());
    assert!(
        !session
            .diagnostics()
            .iter()
            .any(|event| event.code == "session.charaput.refused")
    );
    Ok(())
}

#[test]
fn a_map_load_stages_its_slot_and_a_release_tears_it_down() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(command(0x40, 0x01, &[303]));
    words.extend(command(0x0f, 0, &[]));
    words.extend(command(0x43, 0x01, &[]));
    words.extend(command(0x00, 0, &[]));
    let mut session = session(evd(&words))?;
    session.advance(2)?;
    let slot = session
        .world()
        .map
        .slots
        .slots()
        .get(1)
        .ok_or_else(|| io::Error::other("no slot 1"))?;
    assert_eq!(slot.map, 303);
    assert_eq!(
        slot.resource
            .and_then(|resource| resource.disk)
            .map(|d| d.0),
        Some(509)
    );
    // Slot 1 only stages: the displayed map stays unset.
    assert_eq!(session.world().map.displayed, None);
    session.advance(2)?;
    let slot = session
        .world()
        .map
        .slots
        .slots()
        .get(1)
        .ok_or_else(|| io::Error::other("no slot 1"))?;
    assert_eq!(slot.map, 0);
    assert_eq!(slot.status, 0);
    Ok(())
}

#[test]
fn a_change_map_on_an_empty_slot_is_refused() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(command(0x44, 0x02, &[]));
    words.extend(command(0x00, 0, &[]));
    let mut session = session(evd(&words))?;
    session.run()?;
    assert!(session.world().map.transition.is_none());
    assert!(
        session
            .diagnostics()
            .iter()
            .any(|event| event.code == "session.map.change_refused")
    );
    Ok(())
}

/// Global vibration source metadata remains unqualified: USA DataIndex member8
/// is sentinel. Owning direct play does not invent this admission.
#[test]
fn an_unowned_family_is_reported_with_its_handler_address() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(command(0x80, 0, &[0]));
    words.extend(command(0x00, 0, &[]));
    let mut strict = session(evd(&words))?;
    assert!(strict.run().unwrap_err().to_string().contains("vibration"));
    let mut policy = PlaybackPolicy::default();
    policy.accuracy = lycoris_engine::accuracy::AccuracyPolicy::Preview;
    let mut session = session_with(evd(&words), TestAssets::default(), policy)?;
    session.run()?;
    let reported = session
        .diagnostics()
        .iter()
        .find(|event| {
            event.code == "accuracy.preview.fallback" && event.message.contains("DataIndex member8")
        })
        .ok_or_else(|| io::Error::other("the vibration command was not reported"))?;
    assert!(reported.message.contains("vibration"));
    assert_eq!(session.stats().requests_diagnosed, 1);
    // Per-family accounting: the vibration row carries the one request, and no
    // other family saw anything.
    let families = session.stats().families();
    assert_eq!(families.len(), 1);
    assert_eq!(
        families
            .first()
            .map(|row| (row.0.as_str(), row.1, row.2, row.3)),
        Some(("vibration", 1, 0, 1))
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Engine evidence: character creation
// ---------------------------------------------------------------------------

#[test]
fn create_character_refuses_abstraction_codes_and_reuses_duplicates() -> io::Result<()> {
    let mut store = ActorStore::new();
    assert_eq!(store.create(0, 0, None, 0)?, CreateOutcome::InvalidNumber);
    assert_eq!(
        store.create(9900, 0, None, 0)?,
        CreateOutcome::InvalidNumber
    );
    let first = store.create(1061, 0, None, 0)?;
    let CreateOutcome::Created(id) = first else {
        return Err(io::Error::other("the first create did not create"));
    };
    // The duplicate returns the same slot and changes nothing.
    assert_eq!(store.create(1061, 0, None, 5)?, CreateOutcome::Existing(id));
    assert_eq!(store.live(), 1);
    let created_tick = store
        .get(id)
        .ok_or_else(|| io::Error::other("the actor vanished"))?
        .created_tick;
    assert_eq!(created_tick, 0, "a duplicate must not reinitialise");
    Ok(())
}

#[test]
fn the_character_array_is_one_hundred_and_ninety_six_slots() -> io::Result<()> {
    assert_eq!(ACTOR_SLOTS, 196);
    let mut store = ActorStore::new();
    for index in 0..ACTOR_SLOTS as u32 {
        let outcome = store.create(index + 1, 0, None, 0)?;
        assert!(matches!(outcome, CreateOutcome::Created(_)));
    }
    assert_eq!(store.live(), ACTOR_SLOTS);
    assert_eq!(store.create(9000, 0, None, 0)?, CreateOutcome::Full);
    Ok(())
}

/// A stale [`lycoris_engine::actors::ActorId`] never resolves to whoever moved
/// into the slot: the generation is bumped on both create and remove. Plan
/// section 2's typed generational identifiers, replacing the legacy `id()` keys
/// that `runtime-modules-audit.md` finding 10 records.
#[test]
fn a_recycled_slot_invalidates_the_old_identifier() -> io::Result<()> {
    let mut store = ActorStore::new();
    let CreateOutcome::Created(first) = store.create(1061, 0, None, 0)? else {
        return Err(io::Error::other("no create"));
    };
    assert!(store.remove(first));
    assert!(store.get(first).is_none());
    let CreateOutcome::Created(second) = store.create(1062, 0, None, 0)? else {
        return Err(io::Error::other("no second create"));
    };
    assert_eq!(second.index, first.index, "the slot should be reused");
    assert_ne!(second.generation, first.generation);
    assert!(store.get(first).is_none());
    assert!(store.get(second).is_some());
    Ok(())
}

#[test]
fn the_character_file_formula_answers_only_inside_a_band() -> io::Result<()> {
    let usa = GameBuild::Usa;
    assert_eq!(
        placement::character_file(1, usa).map(|file| file.disk.0),
        Some(1207)
    );
    assert_eq!(
        placement::character_file(1061, usa).map(|file| file.disk.0),
        Some(1572)
    );
    assert_eq!(
        placement::character_file(2225, usa).map(|file| file.disk.0),
        Some(1913)
    );
    assert_eq!(
        placement::character_file(3001, usa).map(|file| file.disk.0),
        Some(1940)
    );
    assert_eq!(
        placement::character_file(4001, usa).map(|file| file.disk.0),
        Some(2127)
    );
    for outside in [0u32, 305, 1000, 1177, 2251, 3187, 4300] {
        assert!(
            placement::character_file(outside, usa).is_none(),
            "{outside} is outside every band"
        );
    }
    Ok(())
}

#[test]
fn a_character_with_no_modelling_data_is_not_drawn() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create_bare(2, 0));
    words.extend(create(10, 0, 0x0000_0001));
    words.extend(command(0x00, 0, &[]));
    let mut session = session(evd(&words))?;
    session.advance(2)?;
    let snapshot = session
        .history()
        .peek(Tick(2))
        .ok_or_else(|| io::Error::other("nothing published"))?;
    let bare = find_actor(snapshot, 2, 0).ok_or_else(|| io::Error::other("no bare actor"))?;
    let loaded = find_actor(snapshot, 10, 0).ok_or_else(|| io::Error::other("no loaded actor"))?;
    assert!(!bare.data_attached);
    assert!(!bare.visible, "no modelling data means nothing to draw");
    assert!(!loaded.data_attached);
    assert!(!loaded.visible);
    Ok(())
}

// ---------------------------------------------------------------------------
// Engine evidence: visibility
// ---------------------------------------------------------------------------

#[test]
fn a_fresh_character_has_a_zero_flag_byte() -> io::Result<()> {
    let mut store = ActorStore::new();
    let CreateOutcome::Created(id) = store.create(1061, 0, None, 0)? else {
        return Err(io::Error::other("no create"));
    };
    let render = store
        .get(id)
        .ok_or_else(|| io::Error::other("no actor"))?
        .render;
    assert!(
        !render.no_render,
        "bit 0 is clear: a new character is visible"
    );
    assert!(
        !render.differential_motion,
        "bit 1 is clear at power-on, not set"
    );
    assert!(!render.hierarchy_transform, "bit 2 is clear at power-on");
    assert!(!render.display_halt);
    assert!(!render.inhibited);
    Ok(())
}

#[test]
fn command_22_writes_the_visibility_bits_it_is_transcribed_to_write() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create(10, 0, 0x0000_0001));
    // Argument bit 7 hides. Bit 1 arms the display halt; bit 2 clear leaves the
    // differential-motion gate set.
    words.extend(command(0x22, 0x01 | 0x80 | 0x02, &[selector(10, 0)]));
    // Argument bit 7 clear shows again; bit 2 set clears the gate.
    words.extend(command(0x22, 0x01 | 0x04, &[selector(10, 0)]));
    words.extend(command(0x00, 0, &[]));
    let mut session = session(evd(&words))?;
    session.advance(2)?;
    let hidden = session
        .history()
        .peek(Tick(2))
        .and_then(|snapshot| find_actor(snapshot, 10, 0).cloned())
        .ok_or_else(|| io::Error::other("nothing published at tick 2"))?;
    assert!(!hidden.visible, "argument bit 7 hides");
    session.advance(1)?;
    let shown = session
        .history()
        .peek(Tick(3))
        .and_then(|snapshot| find_actor(snapshot, 10, 0).cloned())
        .ok_or_else(|| io::Error::other("nothing published at tick 3"))?;
    assert!(shown.visible, "argument bit 7 clear shows");
    let render = {
        let id = session
            .world()
            .actors
            .find(10, 0)
            .ok_or_else(|| io::Error::other("no actor"))?;
        session
            .world()
            .actors
            .get(id)
            .ok_or_else(|| io::Error::other("no actor"))?
            .render
    };
    assert!(!render.display_halt, "the second command's bit 1 is clear");
    assert!(
        !render.differential_motion,
        "argument bit 2 set clears +0x0A bit 1"
    );
    assert!(render.hierarchy_transform, "+0x0A bit 2 is always set");
    assert!(render.inhibited, "InhibitionCharacter always runs");
    Ok(())
}

#[test]
fn command_22_with_child_show_replaces_an_ordinary_hide() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create(10, 0, 0x0000_0001));
    words.extend(command(0x22, 0x81, &[selector(10, 0)]));
    words.extend(command(0x22, 0x41, &[selector(10, 0)]));
    words.extend(command(0x00, 0, &[]));
    let mut session = session(evd(&words))?;
    session.advance(3)?;
    let shown = session
        .history()
        .peek(Tick(3))
        .and_then(|snapshot| find_actor(snapshot, 10, 0).cloned())
        .ok_or_else(|| io::Error::other("nothing published at tick 3"))?;
    assert!(shown.visible, "the with-child show clears shared bit 0");
    let id = session
        .world()
        .actors
        .find(10, 0)
        .ok_or_else(|| io::Error::other("no actor"))?;
    let render = session
        .world()
        .actors
        .get(id)
        .ok_or_else(|| io::Error::other("no actor"))?
        .render;
    assert!(!render.no_render);
    assert!(!render.no_render_with_child);
    Ok(())
}

#[test]
fn every_successful_model_attach_restarts_the_eight_frame_dynamics_blend() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create(10, 0, 0x0000_0001));

    words.extend(command(0x21, 0x01, &[selector(10, 0), 0]));

    words.extend(command(0x22, 0x01, &[selector(10, 0)]));
    words.extend(command(0x00, 0, &[]));
    let mut session = session(evd(&words))?;
    session.advance(1)?;
    let id = session
        .world()
        .actors
        .find(10, 0)
        .ok_or_else(|| io::Error::other("no actor after model load"))?;
    let actor = session
        .world()
        .actors
        .get(id)
        .ok_or_else(|| io::Error::other("no actor after model load"))?;
    assert_eq!(actor.dynamics_blend_serial, 0);
    assert_eq!(actor.dynamics_blend_frames, 0.0);

    session.advance(2)?;
    let actor = session
        .world()
        .actors
        .get(id)
        .ok_or_else(|| io::Error::other("no actor after reattach"))?;
    assert!(actor.data_attached);
    assert_eq!(actor.dynamics_blend_serial, 1);
    assert_eq!(actor.dynamics_blend_frames, 8.0);
    Ok(())
}

#[test]
fn a_render_command_for_a_dead_character_creates_nothing() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(command(0x22, 0x01 | 0x80, &[selector(10, 0)]));
    words.extend(command(0x00, 0, &[]));
    let mut session = session(evd(&words))?;
    session.run()?;

    assert_eq!(session.world().actors.live(), 1);
    assert!(session.world().actors.find_any_variant(1).is_some());
    assert!(session.world().actors.find_any_variant(10).is_none());
    assert!(
        session
            .diagnostics()
            .iter()
            .any(|event| event.code == "session.actor.engine_error")
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Engine evidence: parenting and deletion
// ---------------------------------------------------------------------------

#[test]
fn direct_command_21_deletes_character_and_background_children() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create(2, 0, 0x0000_0001));
    words.extend(create(10, 0, 0x0000_0001));
    words.extend(create(1061, 0, 0x0000_0001));

    words.extend(command(
        0x26,
        0x01 | 0x02 | (1 << 2),
        &[
            selector(10, 0),
            selector(2, 0),
            u32::from_le_bytes(*b"Bip0"),
            u32::from_le_bytes(*b"1 He"),
            u32::from_le_bytes(*b"ad\0\0"),
            0,
        ],
    ));
    words.extend(command(0x26, 0x01 | 0x10, &[selector(1061, 0)]));
    words.extend(command(0x21, 0x01, &[selector(10, 0), 1]));
    words.extend(command(0x21, 0x01, &[selector(1061, 0), 1]));
    words.extend(command(0x00, 0, &[]));
    let mut session = session(evd(&words))?;
    session.advance(7)?;
    assert!(session.world().actors.find(10, 0).is_none());
    assert!(
        session.world().actors.find(1061, 0).is_none(),
        "a background parent does not protect"
    );
    Ok(())
}

#[test]
fn detaching_and_removing_a_parent_both_clear_the_link() -> io::Result<()> {
    let mut store = ActorStore::new();
    let CreateOutcome::Created(parent) = store.create(2, 0, None, 0)? else {
        return Err(io::Error::other("no parent"));
    };
    let CreateOutcome::Created(child) = store.create(10, 0, None, 0)? else {
        return Err(io::Error::other("no child"));
    };
    if let Some(actor) = store.get_mut(child) {
        actor.attachment = Some(Attachment::CharacterBone {
            parent,
            bone: *b"Weapon10\0\0\0\0\0\0\0\0",
            transform: lycoris_engine::placement::AttachedTransform::default(),
        });
    }
    assert!(store.remove(parent));
    let attachment = store
        .get(child)
        .ok_or_else(|| io::Error::other("the child vanished"))?
        .attachment;
    assert!(
        attachment.is_none(),
        "a removed parent leaves no dangling link"
    );
    Ok(())
}

#[test]
fn no_render_with_child_reaches_the_complete_attachment_chain() -> io::Result<()> {
    let mut store = ActorStore::new();
    let CreateOutcome::Created(parent) = store.create(1, 0, None, 0)? else {
        return Err(io::Error::other("parent was not created"));
    };
    let CreateOutcome::Created(child) = store.create(2074, 0, None, 0)? else {
        return Err(io::Error::other("child was not created"));
    };
    let CreateOutcome::Created(grandchild) = store.create(3186, 0, None, 0)? else {
        return Err(io::Error::other("grandchild was not created"));
    };
    if let Some(actor) = store.get_mut(child) {
        actor.attachment = Some(Attachment::CharacterBone {
            parent,
            bone: *b"HandBox_R\0\0\0\0\0\0\0",
            transform: lycoris_engine::placement::AttachedTransform::default(),
        });
    }
    if let Some(actor) = store.get_mut(grandchild) {
        actor.attachment = Some(Attachment::CharacterBone {
            parent: child,
            bone: [0; 16],
            transform: lycoris_engine::placement::AttachedTransform::default(),
        });
    }
    for id in [parent, child, grandchild] {
        if let Some(actor) = store.get_mut(id) {
            actor.data_attached = true;
        }
    }
    store.set_no_render_with_children(parent, true);
    for id in [parent, child, grandchild] {
        let actor = store
            .get(id)
            .ok_or_else(|| io::Error::other("attachment-chain actor vanished"))?;
        assert!(actor.render.no_render);
        assert!(actor.render.no_render_with_child);
        assert!(!actor.render.drawn(actor.data_attached));
    }
    store.set_no_render_with_children(parent, false);
    for id in [parent, child, grandchild] {
        let actor = store
            .get(id)
            .ok_or_else(|| io::Error::other("attachment-chain actor vanished"))?;
        assert!(!actor.render.no_render);
        assert!(!actor.render.no_render_with_child);
        assert!(actor.render.drawn(actor.data_attached));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Policy separation
// ---------------------------------------------------------------------------

/// `event-playback-audit.md` finding 5: playback policy must stay separable
/// from engine behaviour, and every knob must say why it exists.
#[test]
fn every_policy_knob_states_why_it_is_policy() -> io::Result<()> {
    let knobs = PlaybackPolicy::knobs();
    assert!(knobs.len() >= 9);
    for knob in knobs {
        assert!(!knob.name.is_empty());
        assert!(
            !knob.reason.is_empty(),
            "{} must say why it is policy",
            knob.name
        );
        assert!(!knob.default.is_empty());
    }
    let policy = PlaybackPolicy::default();
    // The reference configuration both cutscene savestates were captured in.
    assert!(!policy.widescreen);
    assert!((policy.frame_scale - 1.0).abs() < f32::EPSILON);
    assert!(!policy.message_auto_advance);

    assert_eq!(policy.time_transition_frames, 0);
    Ok(())
}

/// A closed session refuses further work, and a failed one does too. The
/// requirement kept from the six unretained legacy thread-affinity guards.
#[test]
fn a_closed_session_refuses_further_runs() -> io::Result<()> {
    let mut session = session(seeking_script())?;
    session.advance(5)?;
    let lease = session
        .latest()
        .ok_or_else(|| io::Error::other("nothing published"))?;
    session.close();
    assert!(session.run().is_err());
    assert!(session.seek(Tick(2), |_| false).is_err());
    // Closing keeps the lease readable.
    assert_eq!(lease.snapshot().tick, Tick(5));
    Ok(())
}

/// Checkpoint limits are configuration, not constants at the call site.
#[test]
fn the_checkpoint_interval_is_configurable() -> io::Result<()> {
    let mut options = common::session_options();
    options.checkpoints = CheckpointLimits {
        interval: 25,
        bytes: CHECKPOINT_BUDGET_BYTES,
    };
    let mut session = PlaybackSession::start(
        prepared(seeking_script()),
        Box::new(TestAssets::default()),
        options,
    )?;
    session.advance(80)?;
    assert_eq!(session.checkpoints().ticks(), vec![0, 25, 50, 75]);
    Ok(())
}

/// Preparation discovers dependencies from script references without executing
/// anything, and reports what it could not resolve rather than silently
/// omitting it.
#[test]
fn discovery_reports_dynamic_operands_instead_of_dropping_them() -> io::Result<()> {
    let mut words = vec![0, 0];
    // A literal map, and one read out of an event value (argument bit 7).
    words.extend(command(0x40, 0x00, &[303]));
    words.extend(command(0x40, 0x80, &[7]));
    // A literal character, and an abstraction code.
    words.extend(create(1061, 0, 1));
    words.extend(create(9900, 0, 1));
    words.extend(command(0x00, 0, &[]));
    let payload = evd(&words);
    let identity = PreparedIdentity {
        source_revision: "test".to_owned(),
        build: GameBuild::Usa,
        semantic_version: "test",
        layout_version: LAYOUT_VERSION,
    };
    let entry = EventEntry {
        file: 0,
        script: 1,
        mode: 1,
        schedule_percent: 0.0,
    };
    let prepared = PreparedEvent::discover(
        identity,
        entry,
        Arc::from(payload.as_slice()),
        Default::default(),
        |_, _| None,
    )?;
    assert_eq!(prepared.dependencies.maps.len(), 1);
    assert_eq!(
        prepared.dependencies.maps.first().map(|row| row.value),
        Some(303)
    );
    assert_eq!(
        prepared
            .dependencies
            .maps
            .first()
            .and_then(|row| row.disk)
            .map(|d| d.0),
        Some(509)
    );
    assert_eq!(prepared.dependencies.characters.len(), 1);
    // The event-value map and the abstraction code are named, not dropped.
    assert_eq!(prepared.discovery.unresolved.len(), 2);
    assert!(!prepared.discovery.truncated);
    assert!(prepared.discovery.commands_walked >= 5);
    Ok(())
}

fn discovery_payload(commands: &[Vec<u32>]) -> Arc<[u8]> {
    let mut words = vec![0, 0];
    for command in commands {
        words.extend_from_slice(command);
    }
    Arc::from(evd(&words))
}

#[test]
fn discovery_follows_implicit_map_start_and_keeps_same_number_maps_distinct() -> io::Result<()> {
    let template = prepared(evd(&[0, 0]));
    let mut calls = Vec::new();
    let found = PreparedEvent::discover_with_maps(
        PreparedIdentity {
            build: GameBuild::Usa,
            ..template.identity
        },
        template.entry,
        discovery_payload(&[
            command(0x40, 1, &[500]),
            command(0x40, 1, &[501]),
            command(0x44, 0x33, &[]),
        ]),
        Default::default(),
        |map, mode, script| {
            calls.push((map, mode, script));
            Ok(match (map, mode, script) {
                (Some(500 | 501), 3, 0) => Some(discovery_payload(&[command(0x04, 0x83, &[99])])),
                // USA map500/member99+0x30: header80010420, literal2215/100.
                (Some(500), 3, 99) => Some(discovery_payload(&[
                    command(0x20, 1, &[0x0064_08a7, 3, 0x10001, 0x10001]),
                    command(0x04, 3, &[0]),
                ])),
                (Some(501), 3, 99) => Some(discovery_payload(&[create(2216, 100, 1)])),
                _ => None,
            })
        },
    )?;
    assert_eq!(found.discovery.scripts_walked, 5);
    assert_eq!(calls.len(), 4, "cyclic map start is deduplicated");
    assert!(!found.discovery.truncated);
    assert!(found.discovery.unresolved.is_empty());
    assert!(
        found
            .dependencies
            .characters
            .iter()
            .any(|row| row.value == 2215 && row.disk == Some(lycoris_core::DiskIndex(1903)))
    );
    assert!(
        found
            .dependencies
            .characters
            .iter()
            .any(|row| row.value == 2216)
    );
    Ok(())
}

#[test]
fn discovery_follows_load_script_file_into_the_queued_event() -> io::Result<()> {
    let template = prepared(evd(&[0, 0]));
    let mut calls = Vec::new();
    let found = PreparedEvent::discover_with_files(
        template.identity,
        template.entry,
        discovery_payload(&[
            command(0x04, 0x81, &[4]),
            command(0x06, 0, &[750]),
            command(0x04, 0x01, &[1]),
        ]),
        Default::default(),
        |nested| {
            calls.push((nested.file, nested.mode, nested.script));
            Ok(match (nested.file, nested.mode, nested.script) {
                (None, 1, 4) => Some(discovery_payload(&[command(0x40, 1, &[754])])),
                (Some(750), 1, 1) => Some(discovery_payload(&[command(0x40, 1, &[548])])),
                _ => None,
            })
        },
    )?;
    assert!(calls.contains(&(None, 1, 4)), "{calls:?}");
    assert!(calls.contains(&(Some(750), 1, 1)), "{calls:?}");
    assert!(found.dependencies.event_files.contains(&750));
    assert!(
        found.dependencies.maps.iter().any(|row| row.value == 548),
        "the queued event's own map is a dependency: {:?}",
        found.dependencies.maps
    );
    assert!(found.dependencies.maps.iter().any(|row| row.value == 754));
    assert!(found.discovery.unresolved.is_empty());
    Ok(())
}

#[test]
fn discovery_load_script_file_zero_returns_to_the_entry_file() -> io::Result<()> {
    let template = prepared(evd(&[0, 0]));
    let mut calls = Vec::new();
    PreparedEvent::discover_with_files(
        template.identity,
        template.entry,
        discovery_payload(&[
            command(0x06, 0, &[750]),
            command(0x06, 0, &[0]),
            command(0x04, 0x01, &[2]),
        ]),
        Default::default(),
        |nested| {
            calls.push((nested.file, nested.mode, nested.script));
            Ok(None)
        },
    )?;
    assert_eq!(calls, vec![(None, 1, 2)]);
    Ok(())
}

#[test]
fn discovery_with_maps_names_a_cross_file_start_unresolved() -> io::Result<()> {
    let template = prepared(evd(&[0, 0]));
    let mut calls = Vec::new();
    let found = PreparedEvent::discover_with_maps(
        template.identity,
        template.entry,
        discovery_payload(&[command(0x06, 0, &[750]), command(0x04, 0x01, &[1])]),
        Default::default(),
        |map, mode, script| {
            calls.push((map, mode, script));
            Ok(None)
        },
    )?;
    assert!(calls.is_empty(), "{calls:?}");
    assert!(
        found
            .discovery
            .unresolved
            .iter()
            .any(|row| row.opcode == 0x04 && row.value == 1)
    );
    Ok(())
}

#[test]
fn discovery_map_start_flags_and_dynamic_maps_do_not_invent_a_context() -> io::Result<()> {
    for (opcode, argument, enabled) in [
        (0x42, 0, false),
        (0x42, 2, true),
        (0x44, 0x13, false),
        (0x44, 0x33, true),
    ] {
        let template = prepared(evd(&[0, 0]));
        let mut calls = Vec::new();
        let found = PreparedEvent::discover_with_maps(
            template.identity,
            template.entry,
            discovery_payload(&[
                command(0x40, 1, &[500]),
                command(0x40, 0x80, &[7]),
                command(opcode, argument, &[]),
            ]),
            Default::default(),
            |map, mode, script| {
                calls.push((map, mode, script));
                Ok(Some(discovery_payload(&[command(0, 0, &[])])))
            },
        )?;
        assert_eq!(calls.len(), usize::from(enabled));
        assert!(calls.iter().all(|key| *key == (Some(500), 3, 0)));
        assert!(
            found
                .discovery
                .unresolved
                .iter()
                .any(|row| row.opcode == 0x40 && row.value == 7)
        );
    }
    Ok(())
}

#[test]
fn discovery_map_unavailable_and_work_bounds_are_explicit() -> io::Result<()> {
    for limit in [1, 2] {
        let template = prepared(evd(&[0, 0]));
        let found = PreparedEvent::discover_with_maps(
            template.identity,
            template.entry,
            discovery_payload(&[command(0x40, 1, &[500]), command(0x42, 2, &[])]),
            lycoris_engine::session::DiscoveryLimits {
                scripts: limit,
                ..Default::default()
            },
            |_, _, _| Err(io::Error::other("fixture map table unavailable")),
        )?;
        if limit == 1 {
            assert!(found.discovery.truncated);
        } else {
            assert!(found.discovery.unresolved.iter().any(|row| row.value == 0));
            assert!(
                found
                    .diagnostics
                    .iter()
                    .any(|row| row.code == "session.prepare.script_unavailable"
                        && row.message.contains("Some(500)")
                        && row.message.contains("fixture map table unavailable"))
            );
        }
    }
    let template = prepared(evd(&[0, 0]));
    let root = discovery_payload(&[command(0x40, 1, &[500]), command(0x42, 2, &[])]);
    let bytes = root.len();
    let found = PreparedEvent::discover_with_maps(
        template.identity,
        template.entry,
        root,
        lycoris_engine::session::DiscoveryLimits {
            bytes,
            ..Default::default()
        },
        |_, _, _| Ok(Some(discovery_payload(&[command(0, 0, &[])]))),
    )?;
    assert!(found.discovery.truncated);
    assert_eq!(found.discovery.bytes_walked, bytes);
    assert_eq!(found.discovery.scripts_walked, 1);
    Ok(())
}

#[test]
fn discovery_many_maps_and_starts_resolve_only_the_script_budget() -> io::Result<()> {
    let template = prepared(evd(&[0, 0]));
    let mut commands = Vec::new();
    for id in 1..=256 {
        commands.push(command(0x40, 1, &[id]));
        commands.push(command(0x40, 1, &[id]));
        commands.push(command(0x04, 3, &[id]));
    }
    let mut calls = 0;
    let found = PreparedEvent::discover_with_maps(
        template.identity,
        template.entry,
        discovery_payload(&commands),
        lycoris_engine::session::DiscoveryLimits {
            scripts: 4,
            ..Default::default()
        },
        |_, _, _| {
            calls += 1;
            Ok(Some(discovery_payload(&[command(0, 0, &[])])))
        },
    )?;
    assert_eq!(
        calls, 3,
        "root plus three payloads exhausts the four-script budget"
    );
    assert_eq!(found.discovery.scripts_walked, 4);
    assert_eq!(
        found.dependencies.maps.len(),
        256,
        "duplicate operands are folded before the streamed product"
    );
    assert!(found.discovery.truncated);
    Ok(())
}

#[test]
fn discovery_map_script_source_does_not_fix_the_future_displayed_map() -> io::Result<()> {
    let template = prepared(evd(&[0, 0]));
    let found = PreparedEvent::discover_with_maps(
        template.identity,
        template.entry,
        discovery_payload(&[command(0x40, 1, &[500]), command(0x42, 2, &[])]),
        Default::default(),
        |map, mode, script| {
            Ok(match (map, mode, script) {
                (Some(500), 3, 0) => Some(discovery_payload(&[
                    command(0x40, 1, &[501]),
                    command(0x44, 0x33, &[]),
                    command(0x04, 3, &[99]),
                ])),
                (Some(501), 3, 99) => Some(discovery_payload(&[create(2215, 100, 1)])),
                _ => Some(discovery_payload(&[command(0, 0, &[])])),
            })
        },
    )?;
    assert!(!found.discovery.truncated);
    assert!(
        found
            .dependencies
            .characters
            .iter()
            .any(|row| row.value == 2215)
    );
    Ok(())
}

#[test]
fn discovery_interrupted_resolver_cancels_before_any_later_read() -> io::Result<()> {
    let template = prepared(evd(&[0, 0]));
    let mut reads = 0;
    let result = PreparedEvent::discover_with_maps(
        template.identity,
        template.entry,
        discovery_payload(&[
            command(0x40, 1, &[500]),
            command(0x40, 1, &[501]),
            command(0x42, 2, &[]),
        ]),
        Default::default(),
        |_, _, _| {
            reads += 1;
            Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "fixture cancelled",
            ))
        },
    );
    assert_eq!(
        result.err().map(|error| error.kind()),
        Some(io::ErrorKind::Interrupted)
    );
    assert_eq!(reads, 1);
    Ok(())
}

/// Discovery is bounded and says so when a bound stopped it, so an incomplete
/// manifest can never be read as a complete one.
#[test]
fn discovery_reports_its_own_truncation() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(command(0x40, 0x00, &[303]));
    words.extend(command(0x00, 0, &[]));
    let payload = evd(&words);
    let prepared = PreparedEvent::discover(
        PreparedIdentity {
            source_revision: "test".to_owned(),
            build: GameBuild::Usa,
            semantic_version: "test",
            layout_version: LAYOUT_VERSION,
        },
        EventEntry {
            file: 0,
            script: 1,
            mode: 1,
            schedule_percent: 0.0,
        },
        Arc::from(payload.as_slice()),
        lycoris_engine::session::DiscoveryLimits {
            scripts: 0,
            bytes: 4096,
            commands: 16,
        },
        |_, _| None,
    )?;
    assert!(prepared.discovery.truncated);
    assert_eq!(prepared.discovery.scripts_walked, 0);
    Ok(())
}

#[test]
fn persistent_object_colour_changes_snapshot_digest_and_heap_accounting() {
    use lycoris_engine::{animation_colour::ColourObjectId, session::PublishedObjectColour};
    let mut snapshot = posed_snapshot(1, 1, 0);
    let absent = snapshot.digest();
    snapshot.poses[0].object_colours = Some(Vec::new());
    assert_ne!(snapshot.digest(), absent);
    let empty = snapshot.digest();
    let bytes = snapshot.bytes();
    snapshot.poses[0].object_colours = Some(vec![PublishedObjectColour {
        object: ColourObjectId {
            tree_offset: 16,
            node: 3,
        },
        name: [0; 16],
        value: [1.0; 4],
        value_written: true,
        persistence_flags_59d: None,
    }]);
    assert!(snapshot.bytes() >= bytes + std::mem::size_of::<PublishedObjectColour>());
    assert_ne!(snapshot.digest(), empty);
    let written = snapshot.digest();
    snapshot.poses[0].object_colours.as_mut().unwrap()[0].value[3] = 0.25;
    assert_ne!(snapshot.digest(), written);
    let changed = snapshot.digest();
    snapshot.poses[0].object_colours.as_mut().unwrap()[0]
        .object
        .tree_offset += 16;
    assert_ne!(snapshot.digest(), changed);
}

#[test]
fn rail_busy_changes_snapshot_digest_while_the_camera_pose_is_unchanged() {
    let mut boundary = snapshot(1, 0);
    let pose = boundary.camera.clone();
    let settled = boundary.digest();
    boundary.camera.rail_busy = true;
    assert_eq!(boundary.camera.position, pose.position);
    assert_eq!(boundary.camera.target, pose.target);
    assert_eq!(boundary.camera.fov.to_bits(), pose.fov.to_bits());
    assert_ne!(boundary.digest(), settled);
    boundary.camera.rail_busy = false;
    assert_eq!(boundary.digest(), settled);
}

#[test]
fn retained_texture_sidecar_changes_digest_only_when_live_value_changes() {
    use lycoris_engine::{
        animation_colour::ColourObjectId, animation_texture_modifier::TextureModifierValue,
        session::NodeTextureModifierPresentation,
    };
    let baseline = snapshot(1, 1);
    let mut authored = baseline.clone();
    authored.actors[0]
        .texture_modifiers
        .push(NodeTextureModifierPresentation {
            mesh: ColourObjectId {
                tree_offset: 16,
                node: 2,
            },
            segment_offset: 128,
            record_offset: 0x48,
            slot: 3,
            id: 7,
            name: [9, 10],
            initial: TextureModifierValue::Scroll { counters: [0, 0] },
            value: TextureModifierValue::Scroll { counters: [0, 0] },
        });
    assert_eq!(authored.digest(), baseline.digest());
    assert!(authored.bytes() > baseline.bytes());
    let mut live = authored.clone();
    live.actors[0].texture_modifiers[0].value = TextureModifierValue::Scroll { counters: [3, -2] };
    assert_ne!(live.digest(), baseline.digest());
    let restored = live.clone();
    assert_eq!(restored.digest(), live.digest());
    assert_eq!(
        restored.actors[0].texture_modifiers,
        live.actors[0].texture_modifiers
    );
}

#[test]
fn p26_playtime_replay_seek_and_fractional_checkpoint() -> io::Result<()> {
    let mut original = session(seeking_script())?;
    original.set_initial_playtime(123)?;
    original.advance(179)?;
    let clock = original.world().playtime.unwrap();
    assert_eq!(clock.seconds(), 125);
    assert_eq!(clock.subsecond(), 59);
    assert!(original.set_initial_playtime(0).is_err());
    let transcript = original.export_replay_transcript();
    let mut restored = session(seeking_script())?;
    restored.install_replay_transcript(transcript)?;
    while restored.replay_transcript_target().is_some() {
        restored.replay_transcript_step()?;
    }
    assert_eq!(restored.world().playtime, Some(clock));
    assert_eq!(restored.run()?.digest, original.run()?.digest);
    assert_eq!(original.world().playtime.unwrap().seconds(), 126);
    restored.seek(Tick(179), |_| false)?;
    assert_eq!(restored.world().playtime, Some(clock));
    assert_eq!(restored.run()?.digest, original.last_digest());
    Ok(())
}
