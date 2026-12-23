use crate::common;
use common::command;
use common::evd;
use common::selector;

use lycoris_core::{GameBuild, SessionGeneration, Tick};
use lycoris_engine::{
    actors::{ActorStore, CreateOutcome},
    animation_driver::{TRACK_NAME_BYTES, TrackPose},
    history::{HISTORY_BYTES, HISTORY_TICKS, HistoryError, HistoryLimits, TickHistory},
    placement::{Placement, Vector3},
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
use common::{recorded, replay_to};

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
// Run order and rate
// ---------------------------------------------------------------------------

#[test]
fn the_run_order_is_explicit_and_publication_is_last() -> io::Result<()> {
    assert_eq!(
        RUN_ORDER,
        [
            RunPhase::Sync,
            RunPhase::BattleScene,
            RunPhase::EquipmentEffects,
            RunPhase::PrimitiveAnimation,
            RunPhase::Script,
            RunPhase::ActorAnimation,
            RunPhase::Camera,
            RunPhase::Background,
            RunPhase::Actors,
            RunPhase::Message,
            RunPhase::Fade,
            RunPhase::Sound,
            RunPhase::Movie,
            RunPhase::ModelResources,
            RunPhase::CampTask,
            RunPhase::BattleMain,
            RunPhase::FieldControl,
            RunPhase::FormationPause,
            RunPhase::BattleVisuals,
            RunPhase::DynamicsParticles,
            RunPhase::CameraTasks,
            RunPhase::Projectors,
            RunPhase::Vibration,
            RunPhase::CharacterTails,
            RunPhase::ViewCulling,
            RunPhase::SourceMatrices,
            RunPhase::Modifiers,
            RunPhase::CharaDisp,
            RunPhase::BattleVisualTail,
            RunPhase::AutoFocus,
            RunPhase::Publication,
        ]
    );
    assert_eq!(RUN_ORDER.len(), 31);
    Ok(())
}

/// The kicker's culling (level 10) and the character display manager (level
/// 12) keep running while the scene is paused, as the picture does; the
/// projector (level 9) and modifier (level 11) tasks hold.
#[test]
fn view_culling_and_chara_disp_run_while_paused_and_projectors_and_modifiers_hold() {
    assert!(RunPhase::ViewCulling.runs_while_held());
    assert!(RunPhase::CharaDisp.runs_while_held());
    assert!(!RunPhase::Projectors.runs_while_held());
    assert!(!RunPhase::Modifiers.runs_while_held());
}

/// The established rate: tick N is due at `ceil(N * 1e9 / 60)` active
/// nanoseconds. An exact rational, so a long run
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
/// increasing tick tags. Duplicates and skips must be reportable, which is
/// only meaningful if the producer never coalesces.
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
fn speed_write_and_immediate_fade_share_the_current_frame_delta() -> io::Result<()> {
    // A fade advances on creation and again during the normal fade phase.
    // The two advances must total two frames, even after writing half speed.
    let mut words = vec![0, 0, common::header(0x1d, 1, 0, true), 0.5f32.to_bits()];
    words.extend(command(0x67, 0, &[0x0013_0002]));
    words.extend(command(0x0f, 0, &[]));
    words.extend(command(0x00, 0, &[]));
    let mut session = session(evd(&words))?;
    let first = session.run()?;
    assert_eq!(session.history().peek(first.tick).unwrap().sync, 1.0);
    assert_eq!(session.world().fade.get(0).unwrap().working(), 3);
    let next = session.run()?;
    assert_eq!(session.history().peek(next.tick).unwrap().sync, 0.5);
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
// Bounded history and holds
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
                waves: Vec::new(),
                lens_flares: std::sync::Arc::from([]),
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
            event_framing: false,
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
            projectors: Default::default(),
            renderer_constructor_flags_59d: None,
            object_registration: 0,
            background_owner: None,
            root_position_before_animation: None,
            environment_phases: None,
            object_display: Vec::new(),
            object_rates: Vec::new(),
            palette_morphs: Vec::new(),
            waves: Vec::new(),
            lens_flares: std::sync::Arc::from([]),
            focus: lycoris_engine::depth_of_field::FocusDepthState::off(),
            visibility: Default::default(),
            landscape_visibility: Default::default(),
            object_visibility: Default::default(),
            lod_members: Default::default(),
            animation: lycoris_engine::world::map_animation::MapAnimationClock::default(),
            object_animation: Default::default(),
            displayed: None,
            transition: None,
            slots: [(0, 0); 4],
            clock: lycoris_engine::world::clock::WorldClock::default(),

            colour_rate: [1.0; 4],
            background_tint: [128; 3],
            environment_colour: None,
            ambient: None,
            camp_clear: false,
            environment_colour_animation_active: false,
            camera_fog: Default::default(),
            hemisphere: [None; 2],
            light_filters: Default::default(),
            field_landscape_digest: None,
        },
        fade: [None; 3],
        dissolve: None,
        battle_in: None,
        myopia: None,
        mosaics: Vec::new(),
        battle_windows: None,
        script_sprites: Vec::new(),
        particles: lycoris_engine::session::ParticlePresentation::default(),
        sprites: Vec::new(),
        tails: Vec::new(),
        kh2_trails: Vec::new(),
        kh2_frame_history: false,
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

/// Tick history is capped at 240 ticks and 128 MiB. Both are the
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
/// is refused explicitly rather than stored by emptying the ring.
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

/// Held state is never overwritten. A held entry stops the eviction walk and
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
    // The held bytes are still readable and still say what they said.
    assert_eq!(lease.snapshot().tick, Tick(1));
    assert_eq!(lease.snapshot().actors.len(), 1);
    // Dropping the hold releases the entry and the same append now succeeds.
    drop(lease);
    assert_eq!(history.leases_outstanding(), 0);
    history.append(snapshot(4, 1)).map_err(io::Error::from)?;
    assert_eq!(history.newest_tick(), Some(Tick(4)));
    Ok(())
}

/// Ticks must strictly increase, a closed history refuses appends but keeps
/// held entries readable, and retiring a timeline releases the ring without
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

/// Presentation selects the newest picture the audio clock has reached,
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
// Recorded inputs and replay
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

/// A recording session, run `ticks` Runs, and every Run's digest by tick.
fn recorded_run(ticks: u64) -> io::Result<(PlaybackSession, Vec<String>)> {
    let mut session = session(seeking_script())?;
    session.record_inputs(true);
    let digests = session
        .advance(ticks)?
        .into_iter()
        .map(|outcome| outcome.digest)
        .collect();
    Ok((session, digests))
}

/// Recorded inputs reconstruct a cold session at the exact digest, including
/// boundary-latched controls, and leave held-pad state ready for
/// deterministic continuation.
#[test]
fn replay_transcript_reconstructs_and_continues_a_cold_session() -> io::Result<()> {
    use lycoris_engine::{
        message::WindowInput,
        movie::MovieInput,
        pad::{Ps2PadState, RIGHT},
    };

    let mut original = session(seeking_script())?;
    original.record_inputs(true);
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
    let transcript = recorded(&mut original)?;
    assert_eq!((transcript.base_tick, transcript.target_tick), (0, 48));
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

/// Transcript Runs short of the target skip the digest nothing reads; the
/// target still produces the uninterrupted digest.
#[test]
fn replay_transcript_skips_unread_digests_but_not_the_target() -> io::Result<()> {
    let (mut original, digests) = recorded_run(130)?;
    let transcript = recorded(&mut original)?;

    let mut restored = session(seeking_script())?;
    restored.install_replay_transcript(transcript)?;
    restored.skip_unread_replay_digests(true);
    while restored.replay_transcript_target().is_some() {
        let outcome = restored.replay_transcript_step()?;
        let expected = match outcome.tick.0 {
            130 => digests[129].as_str(),
            _ => "",
        };
        assert_eq!(outcome.digest, expected, "tick {}", outcome.tick.0);
    }
    assert_eq!(restored.last_digest(), digests[129]);
    Ok(())
}

/// Replays to earlier targets reproduce the continuous pad that was held
/// there, including a sample on the replay's own target tick.
#[test]
fn replays_reproduce_the_continuous_pad_at_every_target() -> io::Result<()> {
    use lycoris_engine::pad::{DOWN, Ps2PadState, RIGHT, UP};
    let pad = |held| Ps2PadState {
        connected: true,
        held,
        pressed: held,
        ..Ps2PadState::default()
    };
    let mut original = session(seeking_script())?;
    original.record_inputs(true);
    let mut expected = std::collections::BTreeMap::new();
    for tick in 1..=300 {
        if tick == 3 {
            original.set_pad_state(pad(UP));
        }
        if tick == 130 {
            original.set_pad_state(pad(DOWN));
        }
        if tick == 250 {
            original.set_pad_state(pad(RIGHT));
        }
        let outcome = original.run()?;
        expected.insert(tick, outcome.digest);
    }
    let transcript = recorded(&mut original)?;
    assert!(
        transcript
            .boundaries
            .iter()
            .any(|record| record.tick == 250 && record.pad.is_some_and(|p| p.held == RIGHT))
    );
    for target in [130, 270, 2, 5, 250] {
        let (replayed, digest) = replay_to(session(seeking_script())?, &transcript, target)?;
        assert_eq!(digest, expected[&target], "replay to {target}");
        let held = replayed.world().pad.held & (UP | DOWN | RIGHT);
        match target {
            2 => assert_eq!(held, 0, "no pad was sampled before tick 3"),
            5 => assert_eq!(held, UP),
            130 => assert_eq!(held & DOWN, DOWN),
            _ => assert_eq!(held & RIGHT, RIGHT),
        }
    }
    Ok(())
}

/// The game keeps no input history: a session records only when asked, and
/// a take hands over and releases what was recorded.
#[test]
fn a_session_records_inputs_only_when_asked_and_a_take_releases_them() -> io::Result<()> {
    let mut quiet = session(seeking_script())?;
    quiet.advance(30)?;
    assert!(!quiet.records_inputs());
    assert!(quiet.take_recorded_inputs().is_err());

    let (mut recording, _) = recorded_run(40)?;
    let first = recorded(&mut recording)?;
    assert_eq!((first.base_tick, first.target_tick), (0, 40));
    recording.advance(20)?;
    let second = recorded(&mut recording)?;
    assert_eq!((second.base_tick, second.target_tick), (40, 60));
    let mut joined = first.clone();
    joined.append(second.clone())?;
    assert_eq!((joined.base_tick, joined.target_tick), (0, 60));
    assert!(first.clone().append(first).is_err());
    Ok(())
}

/// A replay's target Run executes and publishes its real snapshot.
#[test]
fn a_replay_publishes_the_real_target_picture() -> io::Result<()> {
    let (mut original, digests) = recorded_run(260)?;
    let expected = original
        .history()
        .peek(Tick(120))
        .cloned()
        .ok_or_else(|| io::Error::other("tick 120 has no uninterrupted picture"))?;
    let transcript = recorded(&mut original)?;
    let (replayed, digest) = replay_to(session(seeking_script())?, &transcript, 120)?;
    assert_eq!(digest, digests[119]);
    let actual = replayed
        .history()
        .peek(Tick(120))
        .ok_or_else(|| io::Error::other("the replay published no target picture"))?;
    assert_eq!(actual, &expected);
    assert_eq!(
        replayed
            .interpreter()
            .signal_digest(replayed.world().seeded_digest(actual.digest())),
        digest
    );
    Ok(())
}

/// Entry-time flags are part of a recording from tick zero. A replay to zero
/// restores them, publishes one zero-sync picture with the live slot list,
/// and advances no simulation Run.
#[test]
fn replaying_to_zero_restores_entry_flags_and_publishes_a_zero_sync_picture() -> io::Result<()> {
    let mut original = session(seeking_script())?;
    original.record_inputs(true);
    assert!(original.set_config_event_flag(8000, true));
    original.advance(130)?;
    let transcript = recorded(&mut original)?;

    let (replayed, digest) = replay_to(session(seeking_script())?, &transcript, 0)?;
    assert_eq!(replayed.tick(), Tick(0));
    assert!(replayed.interpreter().flags.get(8000));
    let snapshot = replayed
        .history()
        .peek(Tick(0))
        .ok_or_else(|| io::Error::other("the replay to zero published no initial picture"))?;
    assert_eq!(snapshot.tick, Tick(0));
    assert_eq!(snapshot.sync, 0.0);
    assert_eq!(snapshot.generation, replayed.generation());
    assert!(snapshot.camera_frame.is_none());
    assert_eq!(snapshot.active_slots, replayed.interpreter().active_slots());
    assert_eq!(snapshot.commands, 0);
    assert_eq!(
        replayed
            .interpreter()
            .signal_digest(replayed.world().seeded_digest(snapshot.digest())),
        digest
    );
    Ok(())
}

/// A replay to the terminal Run reproduces uninterrupted completion.
#[test]
fn replaying_to_completion_returns_the_real_terminal_picture() -> io::Result<()> {
    let mut original = session(seeking_script())?;
    original.record_inputs(true);
    let outcomes = original.advance(500)?;
    let terminal = outcomes
        .last()
        .ok_or_else(|| io::Error::other("the uninterrupted event ran no ticks"))?;
    assert!(terminal.finished);
    let terminal_tick = terminal.tick;
    let terminal_digest = terminal.digest.clone();
    let terminal_picture = original
        .history()
        .peek(terminal_tick)
        .cloned()
        .ok_or_else(|| io::Error::other("uninterrupted completion has no picture"))?;
    let transcript = recorded(&mut original)?;

    let (replayed, digest) = replay_to(session(seeking_script())?, &transcript, terminal_tick.0)?;
    assert_eq!(digest, terminal_digest);
    assert!(matches!(replayed.state(), SessionState::Completed));
    let actual = replayed
        .history()
        .peek(terminal_tick)
        .ok_or_else(|| io::Error::other("the terminal replay retained no endpoint picture"))?;
    assert_eq!(actual, &terminal_picture);
    Ok(())
}

/// A retired generation invalidates queued work without touching a reader: the
/// held snapshot keeps its bytes and its old generation, and the session's generation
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

// ---------------------------------------------------------------------------
// Character creation
// ---------------------------------------------------------------------------

/// A stale [`lycoris_engine::actors::ActorId`] never resolves to whoever moved
/// into the slot: the generation is bumped on both create and remove.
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

// ---------------------------------------------------------------------------
// Policy separation
// ---------------------------------------------------------------------------

/// A closed session refuses further work, and a failed one does too.
#[test]
fn a_closed_session_refuses_further_runs() -> io::Result<()> {
    let mut session = session(seeking_script())?;
    session.advance(5)?;
    let lease = session
        .latest()
        .ok_or_else(|| io::Error::other("nothing published"))?;
    session.close();
    assert!(session.run().is_err());
    assert!(session.take_recorded_inputs().is_err());
    // Closing keeps the held snapshot readable.
    assert_eq!(lease.snapshot().tick, Tick(5));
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

/// The script step never tests a command's count: commands 0x06 and 0x04 load
/// their words from the stream, so a short count reads the words after it.
/// Discovery sees the same targets the interpreter will run, while still
/// walking by the declared count.
#[test]
fn discovery_reads_short_counted_targets_from_the_stream() -> io::Result<()> {
    let mut words = vec![0, 0];
    // Declared count 0; the next header doubles as the event file word (64).
    words.extend(command(0x06, 0x00, &[]));
    words.extend(command(0x40, 0x80, &[]));
    // Mode-1 start, declared count 0; the next header is script 64.
    words.extend(command(0x04, 0x01, &[]));
    words.extend(command(0x40, 0x80, &[]));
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
        Default::default(),
        |_, _| None,
    )?;
    assert_eq!(prepared.dependencies.event_files, vec![64]);
    assert_eq!(prepared.dependencies.scripts, vec![(1, 64)]);
    // Every header is still walked as its own command.
    assert_eq!(prepared.discovery.commands_walked, 5);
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
fn lod_members_fold_into_the_digest_only_when_present() -> io::Result<()> {
    use lycoris_engine::lod::{LodGroup, LodMembers};
    let groups = [LodGroup {
        node_index: 1,
        point: [0.0, 0.0, 1000.0],
        ranges: vec![(0.5, 1.0), (0.0, 0.5)],
        levels: vec![vec![2], vec![3]],
        never_shown: Vec::new(),
    }];
    let mut snapshot = snapshot(1, 0);
    let absent = snapshot.digest();
    snapshot.map.lod_members.clear();
    assert_eq!(snapshot.digest(), absent);
    let mut members = LodMembers::new(4, &groups)?;
    snapshot.map.lod_members.insert(20, members.clone());
    let created = snapshot.digest();
    assert_ne!(created, absent);
    members.run(&groups, Some(&lycoris_engine::dynamics::IDENTITY), None)?;
    snapshot.map.lod_members.insert(20, members);
    let selected = snapshot.digest();
    assert_ne!(selected, created);
    snapshot.map.lod_members.clear();
    assert_eq!(snapshot.digest(), absent);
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
fn p26_playtime_replay_and_fractional_continuation() -> io::Result<()> {
    let mut original = session(seeking_script())?;
    original.record_inputs(true);
    original.set_initial_playtime(123)?;
    original.advance(179)?;
    let clock = original.world().playtime.unwrap();
    assert_eq!(clock.seconds(), 125);
    assert_eq!(clock.subsecond(), 59);
    assert!(original.set_initial_playtime(0).is_err());
    let transcript = recorded(&mut original)?;
    let mut restored = session(seeking_script())?;
    restored.install_replay_transcript(transcript.clone())?;
    while restored.replay_transcript_target().is_some() {
        restored.replay_transcript_step()?;
    }
    assert_eq!(restored.world().playtime, Some(clock));
    assert_eq!(restored.run()?.digest, original.run()?.digest);
    assert_eq!(original.world().playtime.unwrap().seconds(), 126);
    let (mut replayed, _) = replay_to(session(seeking_script())?, &transcript, 179)?;
    assert_eq!(replayed.world().playtime, Some(clock));
    assert_eq!(replayed.run()?.digest, original.last_digest());
    Ok(())
}
