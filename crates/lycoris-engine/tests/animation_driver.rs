use crate::common;
use common::command;
use common::evd;
use common::selector;

use lycoris_core::{GameBuild, Tick};
use lycoris_engine::{
    actors::{Actor, ActorStore, CreateOutcome},
    animation_driver::{
        ANIM_KIND_SHIFT, ActorPose, AnimationDriver, AnimationLimits, ClipAddress, EzProcessor,
        EzResolution, FieldLasting, PoseOutcome, PoseRequest, ResolvedClip, TRACK_NAME_BYTES,
        TrackPose,
    },
    checkpoint::SessionCheckpoint,
    complement::{AnimationRequest, behaviour},
    flags::EventFlags,
    rng::EngineRandom,
    session::PlaybackSession,
    world::{EventAssets, PackageFacts, PlaybackPolicy},
};
use std::io;

/// Full World/driver Run consumes the pending Character+10 translation.
/// Verify that ownership separately while measuring the motion it applied.
fn applied_root_step(actor: &Actor, before: [f32; 3]) -> [f32; 3] {
    assert_eq!(
        actor.animation.root_delta, [0.0; 3],
        "Reflect consumed the pending step"
    );
    assert!(!actor.animation.root_delta_world_space);
    assert!(!actor.animation.root_delta_native_frame);
    assert!(
        actor.render.differential_motion,
        "fixture admits applied translation"
    );
    let after = actor.local_position().as_array();
    std::array::from_fn(|lane| after[lane] - before[lane])
}

fn create_with_set(id: u16, variant: u8, set_word: u32) -> Vec<u32> {
    let mut words = common::animation::create_with_set(id, variant, set_word);
    words[0] |= 1 << 31;
    words.extend(command(0x22, 1, &[selector(id, variant)]));
    words
}

use common::animation::animate;

/// The same with argument bit 1, which carries `anim_float_a` — the blend `T`.
fn animate_blended(
    id: u16,
    variant: u8,
    behaviour_word: u32,
    slot: u8,
    index: u32,
    blend: f32,
) -> Vec<u32> {
    command(
        0x23,
        0x01 | 0x02,
        &[
            selector(id, variant),
            behaviour_word,
            (u32::from(slot) + 1) << 24 | index,
            blend.to_bits(),
        ],
    )
}

fn wait_trigger(kind: u8, flags: u16, payload: u32) -> Vec<u32> {
    command(
        0x03,
        0x00,
        &[u32::from(kind) | (u32::from(flags) << 16), payload],
    )
}

/// A three-track "package" the provider below samples: a root track that
/// translates, a track that rotates, and a track driven only through a per-axis
/// lane, so defect D007's separation is visible in every published pose.
use common::animation::{TRACK_NAMES, TRACKS};

/// An asset provider that answers clip facts and poses from arithmetic rather
/// than from a disc, so the stage can be driven without one.
#[derive(Default)]
struct TestAssets {
    ez_idle: bool,
    ez_native_table: bool,
    ez_battle: bool,
    sub_colour_rate: bool,
    full_hierarchy: bool,
    confirmed_complement_cut: bool,
    unsupported_channel: Option<lycoris_engine::animation_driver::PoseChannelGap>,
    facts: Option<PackageFacts>,
    /// Play length per animation index; an index that is absent resolves
    /// nothing, which is the "the provider does not own that" answer.
    lengths: Vec<(u32, f32)>,
    /// Every sample the provider was asked for, in order.
    samples: Vec<(ClipAddress, f32, f32)>,
    /// The clip addresses whose facts were asked for.
    resolved: Vec<ClipAddress>,

    root_lanes: Vec<(u32, [f32; 3])>,

    root_velocity: Option<[f32; 3]>,
}

impl TestAssets {
    fn with_lengths(lengths: &[(u32, f32)]) -> Self {
        Self {
            lengths: lengths.to_vec(),
            ..Self::default()
        }
    }
    fn root_lane(&self, index: u32) -> Option<[f32; 3]> {
        self.root_lanes
            .iter()
            .find(|(candidate, _)| *candidate == index)
            .map(|(_, lane)| *lane)
    }
    fn length(&self, index: u32) -> Option<f32> {
        self.lengths
            .iter()
            .find(|(candidate, _)| *candidate == index)
            .map(|(_, length)| *length)
    }
}

impl EventAssets for TestAssets {
    fn actor_node_tree(
        &mut self,
        _: lycoris_core::DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<std::sync::Arc<lycoris_engine::particles::tree::Hierarchy>>> {
        if self.sub_colour_rate {
            let mut name = [0; 16];
            name[..10].copy_from_slice(b"Bip01 Head");
            let authored = lycoris_engine::dynamics::NodeChannels {
                position: [0.0; 3],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0; 3],
                pivot: lycoris_engine::dynamics::IDENTITY,
                runtime_root: false,
            };
            return Ok(Some(std::sync::Arc::new((
                vec![name],
                vec![authored],
                vec![None],
                vec![0],
            ))));
        }
        if !self.full_hierarchy {
            return Ok(None);
        }
        let names = TRACK_NAMES.map(|bytes| {
            let mut name = [0; 16];
            name[..bytes.len()].copy_from_slice(bytes);
            name
        });
        let node = lycoris_engine::dynamics::NodeChannels {
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            pivot: lycoris_engine::dynamics::IDENTITY,
            runtime_root: false,
        };
        Ok(Some(std::sync::Arc::new((
            names.to_vec(),
            vec![node; TRACKS],
            vec![None; TRACKS],
            vec![0; TRACKS],
        ))))
    }

    fn actor_colour_layout(
        &mut self,
        _: lycoris_core::DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<std::sync::Arc<lycoris_engine::animation_colour::ColourModelLayout>>>
    {
        use lycoris_engine::animation_colour::{
            ColourDestination, ColourModelNode, ColourObjectId,
        };
        let nodes = if self.sub_colour_rate {
            let mut name = [0; 16];
            name[..10].copy_from_slice(b"Bip01 Head");
            let object = ColourObjectId {
                tree_offset: 0,
                node: 0,
            };
            vec![ColourModelNode {
                source_node_type: 1,
                source_group_shadow_volume: false,
                render_flags: 0,
                name_hash: b"Bip01 Head"
                    .iter()
                    .fold(0u32, |sum, byte| sum + u32::from(*byte)),
                name,
                object,
                destination: ColourDestination::Mesh(object),
            }]
        } else if self.full_hierarchy {
            TRACK_NAMES
                .iter()
                .enumerate()
                .map(|(index, bytes)| {
                    let mut name = [0; 16];
                    name[..bytes.len()].copy_from_slice(bytes);
                    let object = ColourObjectId {
                        tree_offset: 0,
                        node: index,
                    };
                    ColourModelNode {
                        source_node_type: 1,
                        source_group_shadow_volume: false,
                        render_flags: 0,
                        name_hash: bytes
                            .iter()
                            .fold(0u32, |hash, byte| hash.wrapping_add(*byte as u32)),
                        name,
                        object,
                        destination: ColourDestination::Mesh(object),
                    }
                })
                .collect()
        } else {
            Vec::new()
        };
        Ok(Some(std::sync::Arc::new(
            lycoris_engine::animation_colour::ColourModelLayout { nodes },
        )))
    }

    fn animation_binding_tracks(
        &mut self,
        address: ClipAddress,
    ) -> io::Result<Option<Vec<lycoris_engine::animation_colour::ColourControllerTrack>>> {
        use lycoris_engine::animation_colour::{ColourControllerTrack, ControllerChannel};
        let channel = || ControllerChannel {
            type_id: 1,
            selector: 0,
            axis: 0,
            per_object_flag: 0,
            parameter_kind: 0,
            key_count: 1,
            parameter: Vec::new(),
        };
        if self.sub_colour_rate {
            return Ok(Some(
                TRACK_NAMES
                    .iter()
                    .enumerate()
                    .map(|(index, label)| {
                        let mut name = [0; 16];
                        name[..label.len()].copy_from_slice(label);
                        ColourControllerTrack {
                            name,
                            name_hash: 0,
                            lookup_name: index == 1,
                            channels: if index == 1 {
                                vec![ControllerChannel {
                                    type_id: if address.set >> ANIM_KIND_SHIFT == 6 {
                                        42
                                    } else {
                                        37
                                    },
                                    selector: 0,
                                    axis: 3,
                                    per_object_flag: 0,
                                    parameter_kind: 0,
                                    key_count: 1,
                                    parameter: Vec::new(),
                                }]
                            } else {
                                Vec::new()
                            },
                        }
                    })
                    .collect(),
            ));
        }
        let mut movebox = [0; 16];
        movebox[..7].copy_from_slice(b"MoveBox");
        let mut tracks = vec![ColourControllerTrack {
            name: movebox,
            name_hash: 0,
            lookup_name: false,
            channels: vec![channel()],
        }];
        if self.full_hierarchy {
            for bytes in TRACK_NAMES.iter().skip(1) {
                let mut name = [0; 16];
                name[..bytes.len()].copy_from_slice(bytes);
                tracks.push(ColourControllerTrack {
                    name,
                    name_hash: 0,
                    lookup_name: true,
                    channels: vec![channel()],
                });
            }
        }
        Ok(Some(tracks))
    }

    fn animation_controller_flags(&mut self, _: ClipAddress) -> io::Result<Option<[u8; 2]>> {
        Ok(Some([0, 0]))
    }

    fn ez_motion(
        &mut self,
        _disk: lycoris_core::DiskIndex,
        request: u8,
        group: u8,
        slots: &[Option<u32>],
    ) -> io::Result<Option<lycoris_engine::animation_driver::EzResolution>> {
        if self.ez_native_table && request >= 17 {
            let Some(authored) = lycoris_assets::motion::ez_motion(request) else {
                return Ok(None);
            };
            let Some((slot, set)) = slots.iter().copied().enumerate().find_map(|(slot, set)| {
                set.filter(|set| set >> ANIM_KIND_SHIFT == 3)
                    .map(|set| (slot as u8, set))
            }) else {
                return Ok(None);
            };
            return Ok(Some(lycoris_engine::animation_driver::EzResolution {
                processor: lycoris_engine::animation_driver::EzProcessor::Battle,
                motion: authored.motion,
                group: authored.group,
                index: u32::from(authored.motion) + u32::from(authored.group) * 50,
                set,
                slot,
            }));
        }
        if self.ez_battle && request == 30 {
            let Some(set) = slots.get(3).copied().flatten() else {
                return Ok(None);
            };
            return Ok(Some(lycoris_engine::animation_driver::EzResolution {
                processor: lycoris_engine::animation_driver::EzProcessor::Battle,
                motion: 1,
                group: 0,
                index: 1,
                set,
                slot: 3,
            }));
        }
        if !self.ez_idle
            || (!self.ez_native_table && !matches!(request, 3 | 11))
            || (self.ez_native_table && request >= 17)
        {
            return Ok(None);
        }
        assert_eq!(group, 0, "Ez IDs do not carry a group override");
        let Some(set) = slots.first().copied().flatten() else {
            return Ok(None);
        };
        let (motion, motion_group) = if self.ez_native_table {
            let authored = lycoris_assets::motion::ez_motion(request).unwrap();
            assert_eq!(
                authored.processor,
                lycoris_assets::motion::EzProcessor::Field
            );
            (authored.motion, authored.group)
        } else {
            (if request == 3 { 2 } else { 1 }, 0)
        };
        Ok(Some(lycoris_engine::animation_driver::EzResolution {
            processor: lycoris_engine::animation_driver::EzProcessor::Field,
            motion,
            group: motion_group,
            index: u32::from(motion) + u32::from(motion_group) * 30,
            set,
            slot: 0,
        }))
    }

    fn field_motion_presence(
        &mut self,
        _disk: lycoris_core::DiskIndex,
        _set: u32,
        group: u8,
    ) -> io::Result<Option<u8>> {
        let base = u32::from(group) * 30;
        let mut flags = if self.length(base + 2).is_some() {
            0x10
        } else {
            0
        };
        if self.length(base + 4).is_some() {
            flags |= 1;
        } else if self.length(base + 3).is_some() {
            flags |= 2;
        }
        if self.length(base + 5).is_some() {
            flags |= 4;
        }
        if self.length(base + 6).is_some() {
            flags |= 8;
        }
        Ok(Some(flags))
    }

    fn package_facts(
        &mut self,
        _disk: lycoris_core::DiskIndex,
    ) -> io::Result<Option<PackageFacts>> {
        // The arithmetic pose fixture models a present RCAD with no Option
        // class; an unanswered RCAD cannot qualify the native Option walk.
        Ok(Some(
            self.facts.unwrap_or_else(common::no_optional_actor_facts),
        ))
    }

    fn clip_facts_at(
        &mut self,
        address: ClipAddress,
        _sample_frame: f32,
        had_controller: bool,
    ) -> io::Result<Option<ResolvedClip>> {
        let Some(length) = self.length(address.index) else {
            return Ok(None);
        };
        self.resolved.push(address);
        Ok(Some(common::animation::resolved_clip(
            length,
            self.root_velocity.unwrap_or([0.0, 0.0, 2.0]),
            had_controller,
        )))
    }

    /// A pose whose values are a deterministic function of the clip and the
    /// frame, so a test can assert what reached the snapshot. Track 0 carries a
    /// whole position that advances with the frame — the root proxy the differ
    /// reads — track 1 a rotation, and track 2 **only** a per-axis lane.
    fn sample_pose(
        &mut self,
        request: PoseRequest<'_>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        self.samples
            .push((request.clip, request.frame, request.blend));
        common::animation::prepare_pose(pose)?;

        if request.clip.set >> ANIM_KIND_SHIFT == 6 {
            let frame = request.frame.max(0.0);
            if let Some(row) = pose.row_mut(1) {
                row.rgba = [
                    Some(frame / 100.0),
                    Some(1.0),
                    Some(0.25),
                    Some(frame / 200.0),
                ];
                row.uv_shift[0] = Some(frame / 49.0);
                if self.sub_colour_rate {
                    row.colour_rate[3] = 0.5;
                    row.colour_rate_written = true;
                    row.colour_rate_lanes = 0b1000;
                }
            }
            if self.sub_colour_rate {
                pose.push_colour_write(lycoris_engine::animation_colour::ColourWrite {
                    track: 1,
                    channel: 0,
                    value: [0.0, 0.0, 0.0, 0.5],
                    lanes: 0b1000,
                })?;
            }
            return Ok(Some(PoseOutcome {
                tracks: TRACKS,
                refusals: 0,
                blended: 0,
                unbound: 0,
                cuts: 0,
                confirmed_cuts: 0,
                unsupported_channel: None,
            }));
        }
        let base = request.frame.max(0.0);
        // Inside the blend the value is pulled toward the stamped snapshot, the
        // way a complement segment does; outside it, it is the clip's own.
        let blending = request.blend > 0.0 && request.frame < 0.0;
        let stamped = || {
            request
                .snapshot
                .and_then(|snapshot| snapshot.point(0))
                .map(|point| point.position)
                .unwrap_or([0.0; 3])
        };
        if let Some(row) = pose.row_mut(0) {
            row.position = Some(match (self.root_lane(request.clip.index), blending) {
                (Some(lane), true) => {
                    let from = stamped();
                    let weight = if request.blend > 0.0 {
                        ((request.blend + request.frame) / request.blend).clamp(0.0, 1.0)
                    } else {
                        1.0
                    };
                    std::array::from_fn(|axis| from[axis] + weight * (lane[axis] - from[axis]))
                }
                (Some(lane), false) => lane,
                (None, true) => stamped(),
                (None, false) => [0.0, 0.0, base],
            });
        }
        let mut outcome = common::animation::finish_pose(pose, base, blending);
        if self.sub_colour_rate {
            if let Some(row) = pose.row_mut(1) {
                row.colour_rate = [0.2, 0.3, 0.4, 1.0];
                row.colour_rate_written = true;
                row.colour_rate_lanes = 0b0111;
            }
            pose.push_colour_write(lycoris_engine::animation_colour::ColourWrite {
                track: 1,
                channel: 0,
                value: [0.2, 0.3, 0.4, 0.0],
                lanes: 0b0111,
            })?;
        }
        outcome.unsupported_channel = self.unsupported_channel;
        if blending && self.confirmed_complement_cut {
            outcome.cuts = 1;
            outcome.confirmed_cuts = 1;
        }
        Ok(Some(outcome))
    }
}

use common::prepared;

fn session_with(payload: Vec<u8>, assets: TestAssets) -> io::Result<PlaybackSession> {
    let mut options = common::session_options();
    options.policy = PlaybackPolicy {
        hero_loaded_at_entry: false,
        ..PlaybackPolicy::default()
    };
    let mut session = PlaybackSession::start(prepared(payload), Box::new(assets), options)?;
    session.record_inputs(true);
    Ok(session)
}

const EVENT_SET: u32 = (5 << ANIM_KIND_SHIFT) | 2;
/// The whole word, high half included, so the mask is exercised.
const EVENT_SET_WORD: u32 = 0x0001_0000 | EVENT_SET;
/// A field set, kind 1 — the one whose motion 1 the type-6 trigger special-cases.
const FIELD_SET_WORD: u32 = 0x0001_0000 | (1 << ANIM_KIND_SHIFT) | 19;

// ---------------------------------------------------------------------------
// The stage order
// ---------------------------------------------------------------------------

#[test]
fn authored_stop_waits_for_walk_endpoint_and_restores() -> io::Result<()> {
    use lycoris_engine::checkpoint::WorldState;
    for (walk, stop) in [(3, 6), (4, 5)] {
        let mut world =
            lycoris_engine::world::World::new(GameBuild::Usa, PlaybackPolicy::default());
        let file = lycoris_engine::placement::character_file(1141, GameBuild::Usa)
            .ok_or_else(|| io::Error::other("test character file absent"))?;
        let CreateOutcome::Created(id) = world.actors.create(1141, 0, Some(file), 0)? else {
            return Err(io::Error::other("actor create failed"));
        };
        let actor = world.actors.get_mut(id).unwrap();
        actor.data_attached = true;
        actor.render.differential_motion = true;
        actor.anim.set_data_attached();
        actor.set_animation_slot(0, FIELD_SET_WORD & 0xffff);
        actor.animation.field_lasting = Some(FieldLasting {
            resolution: EzResolution {
                processor: EzProcessor::Field,
                motion: 2,
                group: 0,
                index: 2,
                set: FIELD_SET_WORD & 0xffff,
                slot: 0,
            },
            request: lycoris_engine::complement::EzRequest {
                request: 3,
                flags: 0x46,
                play_speed: 1.0,
                pending_blend: None,
            },
            pending_blend: None,
        });
        assert!(world.animation.park(
            &mut world.actors,
            id,
            AnimationRequest {
                index: 3,
                slot: 0,
                behaviour: 0x47,
                ..Default::default()
            }
        ));
        let mut assets =
            TestAssets::with_lengths(&[(1, 100.0), (3, 12.0), (4, 12.0), (5, 7.0), (6, 7.0)]);
        world.run_actors(&mut assets, 1.0)?;
        // The field scheduler starts walk3; obtain walk4 through its actual
        // endpoint callback rather than queueing a block it would replace.
        let mut startup = 0;
        while world.actors.get(id).unwrap().anim.running().unwrap().index != walk {
            world.run_actors(&mut assets, 1.0)?;
            startup += 1;
            assert!(startup < 120, "requested walking half never started");
        }
        for _ in 0..3 {
            world.run_actors(&mut assets, 1.0)?;
        }
        // Prove that this admitted fixture can still apply travel without
        // moving the original arrival cut past any startup complement.
        let pre_arrival = WorldState::capture(&world);
        let pre_arrival_digest = world.seeded_digest("arrival-control".into());
        let sample_count = assets.samples.len();
        let resolved_count = assets.resolved.len();
        let mut control_moved = false;
        for _ in 0..16 {
            let before_root_step = world.actors.get(id).unwrap().local_position().as_array();
            world.run_actors(&mut assets, 1.0)?;
            let step = applied_root_step(world.actors.get(id).unwrap(), before_root_step);
            if step[2] > 0.0 {
                control_moved = true;
                break;
            }
        }
        assert!(
            control_moved,
            "the route must apply travel before arrival suppresses it"
        );
        pre_arrival.restore(&mut world)?;
        assert_eq!(
            world.seeded_digest("arrival-control".into()),
            pre_arrival_digest
        );
        assets.samples.truncate(sample_count);
        assets.resolved.truncate(resolved_count);
        assert_eq!(
            world.actors.get(id).unwrap().anim.running().unwrap().index,
            walk
        );
        let before = world.actors.get(id).unwrap().anim.counter();
        assert!(before < 12.0);
        world.animation.move_end_differ_bits(&mut world.actors, id);
        assert!(
            !world
                .animation
                .field_move_arrival(&mut world.actors, &mut assets, id)?
        );
        assert!(world.actors.get(id).unwrap().anim.next_parked().is_none());
        let held_digest = world.seeded_digest("authored-stop".into());
        let saved = WorldState::capture(&world);
        world
            .actors
            .get_mut(id)
            .unwrap()
            .animation
            .field_pending_stop = None;
        assert_ne!(world.seeded_digest("authored-stop".into()), held_digest);
        saved.restore(&mut world)?;
        world
            .actors
            .get_mut(id)
            .unwrap()
            .animation
            .field_switch_countdown = 1;
        assert_ne!(world.seeded_digest("authored-stop".into()), held_digest);
        saved.restore(&mut world)?;
        let mut expected = None;
        for replay in 0..2 {
            if replay != 0 {
                saved.restore(&mut world)?;
                assert_eq!(world.seeded_digest("authored-stop".into()), held_digest);
            }
            let mut trace = Vec::new();
            let mut wait = 0;
            let mut stopped = false;
            for _ in 0..30 {
                let outgoing = world.actors.get(id).unwrap().anim.counter();
                let before_root_step = world.actors.get(id).unwrap().local_position().as_array();
                world.run_actors(&mut assets, 1.0)?;
                let actor = world.actors.get(id).unwrap();
                let running = actor.anim.running().unwrap();
                assert_eq!(
                    applied_root_step(actor, before_root_step),
                    [0.0; 3],
                    "arrival must stop translation while its body pose finishes"
                );
                if !stopped {
                    wait += 1;
                    if running.index != walk {
                        assert_eq!(running.index, stop);
                        assert!(outgoing + 1.0 >= 12.0, "stop cut the walk mid-stride");
                        assert_eq!(actor.anim.blend(), 0.0);
                        assert_eq!(running.repeats, 0);
                        assert!(wait > 1);
                        stopped = true;
                    }
                }
                trace.push((
                    running.index,
                    actor.anim.counter().to_bits(),
                    world.seeded_digest("authored-stop".into()),
                ));
            }
            assert!(stopped, "authored stop never started");
            assert_eq!(
                world.actors.get(id).unwrap().anim.running().unwrap().index,
                1
            );
            if let Some(expected) = &expected {
                assert_eq!(
                    &trace, expected,
                    "restore changed the waiting, stop, or idle sequence"
                );
            } else {
                expected = Some(trace);
            }
        }
    }
    Ok(())
}

#[test]
fn field_walk_uses_presence_and_finishes_its_cycle_without_repeated_commands() -> io::Result<()> {
    // Jack's source presence byte is 1: no move-start, with the second walk
    // half present. Motion 2 resolves to 3 and the finite halves alternate.
    let mut words = vec![0, 0];
    words.extend(create_with_set(1141, 0, EVENT_SET_WORD));
    words.extend(command(0x23, 1, &[selector(1141, 0), 0x40, 11]));
    for _ in 0..14 {
        words.extend(command(0x0f, 0, &[]));
    }

    words.extend(command(0x23, 1, &[selector(1141, 0), 0x46, 3]));
    for _ in 0..40 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0x23, 1, &[selector(1141, 0), 0x40, 11]));
    for _ in 0..20 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0, 0, &[]));
    let start = || {
        let mut assets = TestAssets::with_lengths(&[(1, 100.0), (3, 8.0), (4, 9.0)]);
        assets.ez_idle = true;
        let mut options = common::session_options();
        // Same single-actor fixture rule as `session_with`: no session-entry hero.
        options.policy = PlaybackPolicy {
            hero_loaded_at_entry: false,
            ..PlaybackPolicy::default()
        };
        PlaybackSession::start(prepared(evd(&words)), Box::new(assets), options)
    };
    let mut session = start()?;
    session.advance(30)?;
    // A saved state in the middle of the lasting walk.
    let mid_walk = common::save(&mut session)?;
    session.advance(5)?;
    let moving_at = |tick: u64, animation: Option<u32>| {
        let Some(current) = session.history().peek(Tick(tick)) else {
            return false;
        };
        let Some(previous) = session.history().peek(Tick(tick - 1)) else {
            return false;
        };
        current.actors.iter().any(|actor| {
            assert_eq!(
                actor.root_delta, [0.0; 3],
                "published snapshots follow Reflect"
            );
            animation.is_none_or(|index| actor.animation_index == Some(index))
                && previous
                    .actors
                    .iter()
                    .find(|before| before.id == actor.id)
                    .is_some_and(|before| actor.placement.position.z > before.placement.position.z)
        })
    };
    let moving_ticks = (25..=35).filter(|tick| moving_at(*tick, None)).count();
    assert!(
        moving_ticks >= 6,
        "field walk must publish translation after its four blend ticks, got {moving_ticks}"
    );
    for index in [3, 4] {
        assert!(
            (20..=35).any(|tick| moving_at(tick, Some(index))),
            "walk half {index} must publish root displacement"
        );
    }
    assert_eq!(
        session
            .world()
            .actors
            .iter()
            .next()
            .and_then(|actor| actor.anim.running())
            .map(|block| block.behaviour & 6),
        Some(6)
    );
    let walking = session
        .world()
        .actors
        .iter()
        .next()
        .ok_or_else(|| io::Error::other("no walking actor"))?
        .animation
        .clone();
    assert_eq!(
        walking.field_lasting.map(|state| state.resolution.motion),
        Some(2)
    );
    session.advance(45)?;
    let actor = session
        .world()
        .actors
        .iter()
        .next()
        .ok_or_else(|| io::Error::other("no actor"))?;
    assert!(
        actor.animation.switches >= 5,
        "a lasting walk must cycle by itself"
    );
    assert!(
        actor
            .animation
            .clips_played
            .iter()
            .any(|clip| clip.index == 3)
    );
    assert!(
        !actor
            .animation
            .clips_played
            .iter()
            .any(|clip| matches!(clip.index, 2 | 5 | 6))
    );
    assert!(
        actor
            .animation
            .clips_played
            .iter()
            .any(|clip| clip.index == 4)
    );
    assert_eq!(actor.anim.running().map(|block| block.index), Some(1));
    let settled = actor.animation.clone();
    assert_eq!(session.world().animation.stats().clips_unresolved, 0);
    let mut session = common::restore(start()?, &mid_walk)?;
    session.advance(5)?;
    let restored = session
        .world()
        .actors
        .iter()
        .next()
        .ok_or_else(|| io::Error::other("no restored actor"))?;
    assert_eq!(restored.animation, walking);
    session.advance(45)?;
    assert_eq!(
        session
            .world()
            .actors
            .iter()
            .next()
            .map(|actor| &actor.animation),
        Some(&settled)
    );
    Ok(())
}

#[test]
fn a_deferred_ez_blend_survives_direct_clip_completion() -> io::Result<()> {
    let mut actors = ActorStore::new();
    let file = lycoris_engine::placement::character_file(1141, GameBuild::Usa)
        .ok_or_else(|| io::Error::other("test character file absent"))?;
    let id = match actors.create(1141, 0, Some(file), 0)? {
        CreateOutcome::Created(id) => id,
        other => return Err(io::Error::other(format!("unexpected create: {other:?}"))),
    };
    let actor = actors
        .get_mut(id)
        .ok_or_else(|| io::Error::other("actor absent"))?;
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(0, FIELD_SET_WORD & 0xffff);
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(3, EVENT_SET_WORD);
    actor.animation.direct_motion_count = 1;
    actor.animation.motion_status = 2;
    actor.animation.field_lasting = Some(FieldLasting {
        resolution: EzResolution {
            processor: EzProcessor::Field,
            motion: 1,
            group: 0,
            index: 1,
            set: FIELD_SET_WORD & 0xffff,
            slot: 0,
        },
        request: lycoris_engine::complement::EzRequest {
            request: 11,
            flags: 0,
            pending_blend: Some(45.0),
            play_speed: 1.0,
        },
        pending_blend: Some(45.0),
    });
    let mut driver = AnimationDriver::new(AnimationLimits::default());
    assert!(driver.park(
        &mut actors,
        id,
        AnimationRequest {
            index: 24,
            slot: 3,
            behaviour: behaviour::REPLACE,
            repeats: 0,
            end_frame: 3.0,
            ..AnimationRequest::default()
        }
    ));
    let mut assets = TestAssets::with_lengths(&[(1, 100.0), (24, 3.0)]);

    driver.run(&mut actors, &mut assets, 1.0)?;
    for _ in 0..3 {
        driver.run(&mut actors, &mut assets, 1.0)?;
    }
    let actor = actors
        .get(id)
        .ok_or_else(|| io::Error::other("actor absent after transition"))?;
    let running = actor
        .anim
        .running()
        .ok_or_else(|| io::Error::other("deferred idle did not start"))?;
    assert_eq!((running.slot, running.index), (0, 1));
    assert_eq!(actor.anim.blend(), 45.0);
    assert_eq!(actor.anim.counter(), -45.0);
    assert_eq!(actor.animation.blends, 1);
    assert_eq!(
        actor
            .animation
            .field_lasting
            .and_then(|state| state.pending_blend),
        None
    );
    Ok(())
}

#[test]
fn model_replacement_detaches_status_slot_and_stops_the_replaced_slot() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(command(
        0x20,
        1,
        &[selector(1141, 0), 0x221, 0x101, EVENT_SET_WORD, 0x1801],
    ));
    words[2] |= 1 << 31;
    words.extend(command(0x22, 1, &[selector(1141, 0)]));
    words.extend(animate(1141, 0, 1, 0, 2));
    words.extend(command(0x0f, 0, &[]));
    words.extend(command(0x20, 1, &[selector(1141, 0), 1, 0x202]));
    words.extend(command(0, 0, &[]));
    let mut session = session_with(evd(&words), TestAssets::with_lengths(&[(2, 120.0)]))?;
    session.advance(8)?;
    let actor = session
        .world()
        .actors
        .iter()
        .next()
        .ok_or_else(|| io::Error::other("no actor"))?;
    assert_eq!(actor.modelling_selector, Some(2));
    assert_eq!(actor.animation_slot(0), Some(0xc02));
    assert_eq!(actor.animation_slot(7), None);
    assert_eq!(actor.animation_slot(3), Some(EVENT_SET));
    assert!(actor.anim.running().is_none());
    assert!(
        !actor.data_attached,
        "opcode 0x20's attach argument is zero; the replacement remains resident until opcode 0x22 calls attach data"
    );
    assert_eq!(
        lycoris_engine::session::animation_stats(session.world()).switches,
        1
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Switching through the ring
// ---------------------------------------------------------------------------

#[test]
fn two_parked_blocks_switch_in_ring_order_one_run_at_a_time() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create_with_set(1141, 0, EVENT_SET_WORD));
    // Behaviour 0 on the second block: no replace bit, so it waits for the
    // first clip to finish rather than taking over.
    words.extend(animate(1141, 0, 0, 3, 2));
    words.extend(animate(1141, 0, 0, 3, 4));
    for _ in 0..12 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0x00, 0, &[]));
    // Clip 2 is four frames long, clip 4 is twenty.
    let mut session = session_with(
        evd(&words),
        TestAssets::with_lengths(&[(2, 4.0), (4, 20.0)]),
    )?;
    let mut clips = Vec::new();
    for _ in 0..12 {
        let outcome = session.run()?;
        let snapshot = session
            .history()
            .peek(outcome.tick)
            .ok_or_else(|| io::Error::other("tick not retained"))?;
        if let Some(actor) = snapshot.actors.first() {
            clips.push((
                outcome.tick.0,
                actor.animation_index,
                actor.animation_parked,
            ));
        }
    }
    // The first switch takes clip 2 and leaves clip 4 parked; the succession to
    // clip 4 happens on the Run after clip 2 passes its four-frame end.
    let holding = clips
        .iter()
        .find(|(_, index, parked)| *index == Some(2) && *parked == 1)
        .copied()
        .ok_or_else(|| io::Error::other("clip 2 never ran with clip 4 parked behind it"))?;
    let second = clips
        .iter()
        .find(|(_, index, _)| *index == Some(4))
        .copied()
        .ok_or_else(|| io::Error::other("clip 4 never ran"))?;
    assert_eq!(second.2, 0, "the ring is empty once both have been taken");
    assert!(second.0 > holding.0, "the ring hands blocks out in order");
    assert!(
        clips
            .iter()
            .all(|(tick, index, _)| *tick >= second.0 || *index != Some(4)),
        "clip 4 never runs before its succession tick"
    );
    let stats = lycoris_engine::session::animation_stats(session.world());
    assert_eq!(stats.parked, 2);
    assert_eq!(stats.switches, 2);
    Ok(())
}

// ---------------------------------------------------------------------------
// The complement capture — engine evidence
// ---------------------------------------------------------------------------

#[test]
fn a_switch_stamps_the_complement_from_the_previous_pose() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create_with_set(1141, 0, EVENT_SET_WORD));
    words.extend(animate(1141, 0, 1, 3, 2));
    for _ in 0..5 {
        words.extend(command(0x0f, 0, &[]));
    }
    // A replace with T = 10.0 while clip 2 is still running.
    words.extend(animate_blended(1141, 0, 1, 3, 4, 10.0));
    for _ in 0..12 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0x00, 0, &[]));
    let mut session = session_with(
        evd(&words),
        TestAssets {
            full_hierarchy: true,
            ..TestAssets::with_lengths(&[(2, 60.0), (4, 60.0)])
        },
    )?;
    let mut before_switch = None;
    let mut at_switch = None;
    for _ in 0..14 {
        let outcome = session.run()?;
        let snapshot = session
            .history()
            .peek(outcome.tick)
            .ok_or_else(|| io::Error::other("tick not retained"))?;
        let Some(actor) = snapshot.actors.first() else {
            continue;
        };
        if actor.animation_index == Some(2) {
            before_switch = snapshot
                .poses
                .first()
                .and_then(|pose| pose.tracks.get(1))
                .and_then(|track| track.pose.rotation);
        }
        if actor.animation_index == Some(4) && at_switch.is_none() {
            at_switch = Some((
                actor.animation_counter,
                actor.animation_blend,
                actor.animation_serial,
            ));
        }
    }
    let frozen = before_switch.ok_or_else(|| io::Error::other("clip 2 published no pose"))?;
    let (counter, blend, serial) = at_switch.ok_or_else(|| io::Error::other("no switch taken"))?;

    assert!(
        (counter + 10.0).abs() < 1e-6,
        "counter is -T, got {counter}"
    );
    assert!((blend - 10.0).abs() < 1e-6);
    assert_eq!(serial, 1);

    let actor = session
        .world()
        .actors
        .iter()
        .next()
        .ok_or_else(|| io::Error::other("no actor"))?;
    let stamped = actor
        .animation
        .complement
        .point(1)
        .ok_or_else(|| io::Error::other("no complement point for track 1"))?;
    assert!(stamped.stamped, "the outgoing clip drove hierarchy track 1");
    assert_eq!(stamped.rotation, frozen);
    let stats = lycoris_engine::session::animation_stats(session.world());
    assert_eq!(stats.complement_blends, 1);
    assert!(stats.blended_ticks > 0);
    Ok(())
}

// ---------------------------------------------------------------------------
// Pose publication
// ---------------------------------------------------------------------------

#[test]
fn the_published_pose_keeps_per_axis_lanes_apart_from_whole_positions() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create_with_set(1141, 0, EVENT_SET_WORD));
    words.extend(animate(1141, 0, 1, 3, 2));
    for _ in 0..4 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0x00, 0, &[]));
    let mut session = session_with(evd(&words), TestAssets::with_lengths(&[(2, 60.0)]))?;
    session.advance(6)?;
    let latest = session
        .history()
        .newest_tick()
        .ok_or_else(|| io::Error::other("nothing published"))?;
    let snapshot = session
        .history()
        .peek(latest)
        .ok_or_else(|| io::Error::other("tick not retained"))?;
    let pose = snapshot
        .poses
        .first()
        .ok_or_else(|| io::Error::other("no pose published"))?;
    assert_eq!(pose.tracks.len(), TRACKS);
    assert_eq!(pose.clip.map(|clip| clip.index), Some(2));
    assert_eq!(pose.clip.map(|clip| clip.kind()), Some(5));
    assert_eq!(pose.clip.map(|clip| clip.entry()), Some(2));
    assert_eq!(pose.clip.map(|clip| clip.member()), Some(4));
    assert_eq!(pose.refusals, 0);
    for (index, expected) in TRACK_NAMES.iter().enumerate() {
        let track = pose
            .tracks
            .get(index)
            .ok_or_else(|| io::Error::other("missing track row"))?;
        assert_eq!(track.name(), *expected);
        assert_eq!(track.name.len(), TRACK_NAME_BYTES);
    }
    let root = pose
        .tracks
        .first()
        .ok_or_else(|| io::Error::other("missing root"))?;
    let head = pose
        .tracks
        .get(1)
        .ok_or_else(|| io::Error::other("missing head"))?;
    let lantern = pose
        .tracks
        .get(2)
        .ok_or_else(|| io::Error::other("missing lantern"))?;
    assert!(root.pose.position.is_some());
    assert_eq!(root.pose.position_axis, [None; 3]);
    assert!(head.pose.rotation.is_some());
    assert_eq!(head.pose.visibility, Some(1.0));
    // The D007 separation: a lane, and no whole position that could have
    // swallowed it.
    assert_eq!(lantern.pose.position, None);
    assert!(lantern.pose.position_axis[1].is_some());
    assert_eq!(lantern.pose.position_axis[0], None);
    assert_eq!(lantern.pose.position_axis[2], None);
    // The head-look stage runs between the pose and hierarchy evaluation and
    // writes rotations only, so the lane survives it (`head-look.md`, D007).
    assert!(
        session
            .diagnostics()
            .iter()
            .all(|event| event.code != "session.animation.head_look_capture")
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// The checkpoint round trip
// ---------------------------------------------------------------------------

/// A checkpoint carries the whole animation state — the ring, both cursors, the
/// counter, the blend and **both complement snapshots** — because all of it
/// lives on the actor and `WorldState::capture` clones the [`ActorStore`]. A
/// restore into a session that has run past it reproduces the state exactly,
/// which is what makes a seek into the middle of a blend correct.
#[test]
fn a_checkpoint_round_trip_restores_the_ring_cursors_and_complement() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create_with_set(1141, 0, EVENT_SET_WORD));
    words.extend(animate(1141, 0, 1, 3, 2));
    for _ in 0..4 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(animate_blended(1141, 0, 1, 3, 4, 10.0));
    // A third block parked behind the blend, so the ring is not empty.
    words.extend(animate(1141, 0, 0, 3, 2));
    for _ in 0..20 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0x00, 0, &[]));
    let mut session = session_with(
        evd(&words),
        TestAssets::with_lengths(&[(2, 60.0), (4, 60.0)]),
    )?;
    // Run to a tick that is inside the blend.
    session.advance(8)?;
    let capture = {
        let actor = session
            .world()
            .actors
            .iter()
            .next()
            .ok_or_else(|| io::Error::other("no actor"))?;
        (
            actor.anim.counter(),
            actor.anim.blend(),
            actor.anim.cursors(),
            actor.anim.parked(),
            actor.anim.serial(),
            actor.animation.complement.clone(),
            actor.animation.clip,
        )
    };
    assert!(capture.0 < 0.0, "the capture tick is inside the blend");
    assert!(capture.3 > 0, "a block is still parked");
    let checkpoint = SessionCheckpoint::capture(
        session.generation(),
        session.interpreter(),
        session.world(),
        session.last_digest(),
    );
    let digest_at_capture = session.last_digest().to_owned();
    // Run well past it, then restore into a *fresh* interpreter and world,
    // which proves the checkpoint carries the state rather than the live world
    // still holding it.
    session.advance(12)?;
    {
        let actor = session
            .world()
            .actors
            .iter()
            .next()
            .ok_or_else(|| io::Error::other("no actor"))?;
        assert_ne!(actor.anim.counter(), capture.0, "the state moved on");
    }
    let restored = {
        let mut interpreter = lycoris_engine::interpreter::Interpreter::new(
            EventFlags::from_words([0; 256]),
            EngineRandom::from_seed(1),
        );
        let mut world =
            lycoris_engine::world::World::new(GameBuild::Debug, PlaybackPolicy::default());
        checkpoint.restore(&mut interpreter, &mut world)?;
        let actor = world
            .actors
            .iter()
            .next()
            .ok_or_else(|| io::Error::other("no actor after restore"))?;
        (
            actor.anim.counter(),
            actor.anim.blend(),
            actor.anim.cursors(),
            actor.anim.parked(),
            actor.anim.serial(),
            actor.animation.complement.clone(),
            actor.animation.clip,
        )
    };
    assert_eq!(restored.0.to_bits(), capture.0.to_bits());
    assert_eq!(restored.1.to_bits(), capture.1.to_bits());
    assert_eq!(restored.2, capture.2, "both ring cursors are restored");
    assert_eq!(restored.3, capture.3, "the parked block is restored");
    assert_eq!(restored.4, capture.4);
    assert_eq!(restored.5, capture.5, "the complement snapshot is restored");
    assert_eq!(restored.6, capture.6);
    // And a replay of the recording reproduces the digest uninterrupted
    // execution published at that tick — with the animation state in the
    // digest, so a replay into a blend has to reproduce the blended pose too.
    let fresh = session_with(
        evd(&words),
        TestAssets::with_lengths(&[(2, 60.0), (4, 60.0)]),
    )?;
    let (_, digest) = common::replay_to(fresh, &common::recorded(&mut session)?, 8)?;
    assert_eq!(digest, digest_at_capture);
    Ok(())
}

// ---------------------------------------------------------------------------
// The type-6 trigger — engine evidence
// ---------------------------------------------------------------------------

#[test]
fn an_event_clip_holds_a_type_six_trigger_until_it_ends() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create_with_set(1141, 0, EVENT_SET_WORD));
    words.extend(animate(1141, 0, 1, 3, 2));
    // Type 6, flag 0x0001, on character 1141 variant 0.
    words.extend(wait_trigger(6, 0x0001, selector(1141, 0)));
    words.extend(command(0x0f, 0, &[]));
    words.extend(command(0x00, 0, &[]));
    // Five clip frames at `gfSyncCount == 1`.
    let mut session = session_with(evd(&words), TestAssets::with_lengths(&[(2, 5.0)]))?;
    let mut released_at = None;
    for _ in 0..20 {
        let outcome = session.run()?;
        if outcome.finished {
            released_at = Some(outcome.tick.0);
            break;
        }
    }
    let released = released_at.ok_or_else(|| io::Error::other("the wait never released"))?;
    // The wait cannot release before the clip's five frames have elapsed.
    assert!(
        released >= 6,
        "the trigger released at tick {released}, before the five-frame clip ended"
    );
    assert!(released <= 12, "the trigger released at tick {released}");
    let stats = lycoris_engine::session::animation_stats(session.world());
    assert_eq!(stats.clips_finished, 1);
    Ok(())
}

// ---------------------------------------------------------------------------
// Engine evidence — the Jack savestate
// ---------------------------------------------------------------------------

#[test]
fn a_loop_relatches_the_root_proxy_instead_of_snapping_backwards() -> io::Result<()> {
    // Integer and fractional endpoints exercise zero/nonzero overshoot.
    for length in [5.0, 2.5] {
        let mut words = vec![0, 0];
        words.extend(create_with_set(1141, 0, EVENT_SET_WORD));
        words.extend(command(
            0x23,
            0x21,
            &[selector(1141, 0), 2, (4u32 << 24) | 2, u32::MAX],
        ));
        for _ in 0..24 {
            words.extend(command(0x0f, 0, &[]));
        }
        words.extend(command(0x00, 0, &[]));
        let mut session = session_with(evd(&words), TestAssets::with_lengths(&[(2, length)]))?;
        let mut started = false;
        for _ in 0..24 {
            let before_root_step = session
                .world()
                .actors
                .iter()
                .next()
                .map_or([0.0; 3], |actor| actor.local_position().as_array());
            session.run()?;
            if let Some(actor) = session.world().actors.iter().next() {
                let step = applied_root_step(actor, before_root_step);
                if actor
                    .anim
                    .running()
                    .is_some_and(|request| request.index == 2)
                {
                    if started {
                        assert_eq!(
                            step,
                            [0.0, 0.0, 1.0],
                            "every admitted step, including endpoint+overshoot, carries one frame of travel"
                        );
                    }
                    started = true;
                }
            }
        }
        assert!(lycoris_engine::session::animation_stats(session.world()).loops >= 2);
        assert!(
            !session
                .diagnostics()
                .iter()
                .any(|event| event.code == "session.animation.loop_reset_sample_untaken")
        );
    }
    Ok(())
}

#[test]
fn full_list_root_travel_includes_final_counter_after_endpoint_fold() -> io::Result<()> {
    // The provider's root lane is `[0, 0, frame]`, so the clip carries one
    // unit of Z a frame and a full play of index 2 is five units.
    for (end_frame, want) in [
        (None, 5.0f32),
        (Some(2.0f32), 2.0f32),
        (Some(2.5f32), 3.0f32),
    ] {
        let mut words = vec![0, 0];
        words.extend(create_with_set(1062, 0, EVENT_SET_WORD));

        let mut operands = vec![selector(1062, 0), 0x03, (4u32 << 24) | 2];
        let mut argument = 0x01u8;
        if let Some(end) = end_frame {
            argument |= 0x08;
            operands.push(end.to_bits());
        }
        words.extend(command(0x23, argument, &operands));
        for _ in 0..12 {
            words.extend(command(0x0f, 0, &[]));
        }
        words.extend(command(0x00, 0, &[]));
        let mut session = session_with(evd(&words), TestAssets::with_lengths(&[(2, 5.0)]))?;
        let mut travelled = 0.0f32;
        for _ in 0..12 {
            let before_root_step = session
                .world()
                .actors
                .iter()
                .next()
                .map_or([0.0; 3], |actor| actor.local_position().as_array());
            session.run()?;
            if let Some(actor) = session.world().actors.iter().next() {
                travelled += applied_root_step(actor, before_root_step)[2];
            }
        }
        assert!(
            (travelled - want).abs() < 1e-4,
            "end frame {end_frame:?} published {travelled} units of root travel, want {want}"
        );
        let stats = lycoris_engine::session::animation_stats(session.world());
        assert_eq!(stats.clips_finished, 1);
        assert!(
            session
                .world()
                .actors
                .iter()
                .next()
                .unwrap()
                .anim
                .running()
                .is_none()
        );
        if end_frame == Some(2.5) {
            assert_eq!(
                stats.root_proxy_clamped, 0,
                "default full-list publication evaluates the live counter after endpoint folding"
            );
        }
    }
    Ok(())
}

#[test]
fn a_forced_replace_inside_a_complement_folds_only_the_ramp_step() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create_with_set(1141, 0, EVENT_SET_WORD));
    // Clip 2 ramps from the zero snapshot to a constant lane 140 units away
    // over T = 10; behaviour bit 0 replaces it while the counter is negative.
    words.extend(animate_blended(1141, 0, 2, 3, 2, 10.0));
    for _ in 0..3 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(animate(1141, 0, 3, 3, 3));
    for _ in 0..8 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0x00, 0, &[]));
    let assets = TestAssets {
        lengths: vec![(2, 20.0), (3, 20.0)],
        root_lanes: vec![(2, [0.0, 0.0, -140.0])],
        ..TestAssets::default()
    };
    let mut session = session_with(evd(&words), assets)?;
    let mut published = Vec::new();
    for _ in 0..12 {
        let before_root_step = session
            .world()
            .actors
            .iter()
            .next()
            .map_or([0.0; 3], |actor| actor.local_position().as_array());
        session.run()?;
        if let Some(actor) = session.world().actors.iter().next() {
            published.push(applied_root_step(actor, before_root_step));
        }
    }
    // USA SetOneValue220290 reads the same complemented controller that
    // SetValues220100 advanced the proxy along, so the switch folds one
    // 14-unit ramp step, never the unblended lane minus the ramp's value.
    let worst = published
        .iter()
        .map(|delta| delta[2].abs())
        .fold(0.0f32, f32::max);
    assert!(
        worst <= 14.0 + 1e-3,
        "a Run published {worst} of Z travel: {published:?}"
    );
    assert!(
        published
            .iter()
            .any(|delta| (delta[2] + 14.0).abs() <= 1e-3),
        "the switch still folds the outgoing ramp step: {published:?}"
    );
    Ok(())
}

#[test]
fn appended_uv_shift_dynamics_and_rgba_lanes_keep_undriven_bytes() {
    const APPENDED: usize = 9;
    /// The light intensity and its three colour lanes, before the new tail.
    const LIGHT: usize = 4;
    /// The two kind-5 UV-modifier lanes appended after every version-5 lane.
    const UV_MODIFIER: usize = 2;
    /// Three scale-axis lanes, SAF323 friction, and target roll follow the older tail.
    const LATE: usize = 5;
    let quiet = TrackPose::default();
    let lanes = quiet.lanes();
    assert_eq!(
        lanes.len(),
        lycoris_engine::animation_driver::TRACK_POSE_LANES
    );
    for lane in lanes
        .iter()
        .rev()
        .take(APPENDED + LIGHT + UV_MODIFIER + LATE)
    {
        assert!(
            lane.is_none(),
            "an undriven track publishes no UV shift, dynamics blend, RGBA, light or UV-modifier lane"
        );
    }
    assert!(!quiet.is_driven());
    let driven = TrackPose {
        uv_shift: [None, Some(0.5), None, None],
        ..TrackPose::default()
    };
    assert!(driven.is_driven());
    let lanes = driven.lanes();
    let tail = &lanes[lanes.len() - LATE - APPENDED - LIGHT - UV_MODIFIER
        ..lanes.len() - LATE - LIGHT - UV_MODIFIER];
    assert_eq!(
        tail,
        [None, Some(0.5), None, None, None, None, None, None, None]
    );
    // Every lane before the tail is identical to the quiet row's, so nothing
    // that already published moved.
    assert_eq!(
        lanes[..lanes.len() - LATE - APPENDED - LIGHT - UV_MODIFIER],
        quiet.lanes()[..lanes.len() - LATE - APPENDED - LIGHT - UV_MODIFIER]
    );

    let dynamics = TrackPose {
        dynamics_blend: Some(0.375),
        ..TrackPose::default()
    };
    assert!(dynamics.is_driven());
    assert_eq!(
        dynamics.lanes()[lanes.len() - LATE - 5 - LIGHT - UV_MODIFIER],
        Some(0.375)
    );

    // The wing tint: the three RGB lanes and the alpha are the four before the
    // light lanes, in quad order, and a track that carries only them is driven.
    let wing = TrackPose {
        rgba: [Some(0.215_97), Some(1.473_3), Some(0.326_14), Some(0.7)],
        ..TrackPose::default()
    };
    assert!(wing.is_driven());
    assert_eq!(
        wing.lanes()[lanes.len() - LATE - 4 - LIGHT - UV_MODIFIER
            ..lanes.len() - LATE - LIGHT - UV_MODIFIER],
        [Some(0.215_97), Some(1.473_3), Some(0.326_14), Some(0.7)]
    );

    // These were the last version-5 lanes, so an actor with no light channel folds the
    // bytes it folded before they existed: the presence mask's word above bit
    // 32 is unchanged and no value is emitted (`PosePage::build`).
    let light = TrackPose {
        light_intensity: Some(0.454_715_6),
        light_colour: [Some(0.509_864_1), None, Some(0.877_916_2)],
        ..TrackPose::default()
    };
    assert!(light.is_driven());
    assert_eq!(
        light.lanes()[lanes.len() - LATE - LIGHT - UV_MODIFIER..lanes.len() - LATE - UV_MODIFIER],
        [
            Some(0.454_715_6),
            Some(0.509_864_1),
            None,
            Some(0.877_916_2)
        ]
    );
    assert_eq!(
        light.lanes()[..lanes.len() - LATE - LIGHT - UV_MODIFIER],
        quiet.lanes()[..lanes.len() - LATE - LIGHT - UV_MODIFIER],
        "a light channel moves no lane that already published"
    );

    let wave = TrackPose {
        uv_modifier: [Some(0.857_142_8), Some(0.0)],
        ..TrackPose::default()
    };
    assert!(wave.is_driven());
    assert_eq!(
        wave.lanes()[lanes.len() - LATE - UV_MODIFIER..lanes.len() - LATE],
        [Some(0.857_142_8), Some(0.0)],
        "the native Wave01 modifier pair is appended after every version-5 lane"
    );
    assert_eq!(
        wave.lanes()[..lanes.len() - LATE - UV_MODIFIER],
        quiet.lanes()[..lanes.len() - LATE - UV_MODIFIER]
    );
}

// ---------------------------------------------------------------------------
// The second controller
// ---------------------------------------------------------------------------

fn create_attached(id: u16, variant: u8, set_word: u32) -> Vec<u32> {
    let mut words = common::animation::create_with_set(id, variant, set_word);

    words.extend(command(0x22, 0x01, &[selector(id, variant)]));
    words
}

#[test]
fn sampled_render_channel_stops_strict_and_preview_continues() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create_with_set(1141, 0, EVENT_SET_WORD));
    words.extend(animate(1141, 0, 1, 3, 2));
    for _ in 0..5 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0x00, 0, &[]));
    let payload = evd(&words);
    let assets = || TestAssets {
        unsupported_channel: Some(lycoris_engine::animation_driver::PoseChannelGap {
            finding: "AC02",
            channel: 40,
            track: 1,
        }),
        ..TestAssets::with_lengths(&[(2, 60.0)])
    };
    let mut strict = session_with(payload.clone(), assets())?;
    let error = strict
        .advance(8)
        .expect_err("strict sampled channel must stop");
    let fault = error
        .get_ref()
        .and_then(|value| value.downcast_ref::<lycoris_engine::accuracy::UnsupportedBehavior>())
        .expect("typed AC02 stop");
    assert_eq!(fault.finding, "AC02");
    assert!(
        fault.tick > strict.world().tick(),
        "failed Run rolls back before publication"
    );
    let mut options = common::session_options();
    options.policy = PlaybackPolicy {
        hero_loaded_at_entry: false,
        accuracy: lycoris_engine::accuracy::AccuracyPolicy::Preview,
        ..PlaybackPolicy::default()
    };
    let mut preview = PlaybackSession::start(prepared(payload), Box::new(assets()), options)?;
    preview.advance(8)?;
    Ok(())
}

#[test]
fn a_main_switch_and_stop_animation_leave_the_sub_running_and_command_25_stops_it() -> io::Result<()>
{
    let mut words = vec![0, 0];
    words.extend(create_attached(1141, 0, EVENT_SET_WORD));
    words.extend(animate(1141, 0, 0, 3, 2));
    words.extend(command(0x0f, 0, &[]));
    words.extend(command(0x0f, 0, &[]));
    // A forced replacement onto another clip: behaviour bit 0.
    words.extend(animate(1141, 0, 1, 3, 4));
    words.extend(command(0x0f, 0, &[]));

    words.extend(command(0x25, 0x01, &[selector(1141, 0)]));
    words.extend(command(0x0f, 0, &[]));
    words.extend(command(0x00, 0, &[]));
    let mut session = session_with(
        evd(&words),
        TestAssets::with_lengths(&[(2, 200.0), (4, 200.0), (1, 99.0)]),
    )?;
    session.advance(9)?;
    let actor = session
        .world()
        .actors
        .iter()
        .next()
        .ok_or_else(|| io::Error::other("no actor"))?;
    assert!(
        actor.anim.running().is_none(),
        "opcode 0x25's main arm stopped the first controller"
    );
    assert!(
        actor.animation.sub.running().is_some(),
        "neither ChangeAnimation_sub nor StopAnimation touches +0x304"
    );
    assert!(
        actor.animation.sub_frame > 0.0,
        "the second controller kept counting across both"
    );

    // Now the sub arm of the same command.
    let mut words = vec![0, 0];
    words.extend(create_attached(1141, 0, EVENT_SET_WORD));
    words.extend(animate(1141, 0, 0, 3, 2));
    words.extend(command(0x0f, 0, &[]));
    words.extend(command(0x0f, 0, &[]));
    words.extend(command(0x25, 0x41, &[selector(1141, 0)]));
    words.extend(command(0x0f, 0, &[]));
    words.extend(command(0x00, 0, &[]));
    let mut session = session_with(
        evd(&words),
        TestAssets::with_lengths(&[(2, 200.0), (1, 99.0)]),
    )?;
    session.advance(8)?;
    let actor = session
        .world()
        .actors
        .iter()
        .next()
        .ok_or_else(|| io::Error::other("no actor"))?;
    assert!(
        actor.animation.sub.running().is_none(),
        "0x002F21B8 reaches StopSubAnimation (0x002A4BF0)"
    );
    assert!(
        actor.anim.running().is_some(),
        "and leaves the main controller alone"
    );
    let row = actor
        .animation
        .pose
        .row(1)
        .ok_or_else(|| io::Error::other("no row 1"))?;
    assert_eq!(
        row.rgba, [None; 4],
        "with the sub stopped the main clip's own row is published again"
    );
    let stats = lycoris_engine::session::animation_stats(session.world());
    assert_eq!(stats.sub_arms, 1);
    assert_eq!(stats.sub_stops, 1);
    Ok(())
}

#[test]
fn clone_admission_does_not_advance_a_clock_or_bypass_the_source_halt() -> io::Result<()> {
    use lycoris_engine::actors::CloneOutcome;
    let mut actors = ActorStore::new();
    let file = lycoris_engine::placement::character_file(1141, GameBuild::Usa).unwrap();
    let CreateOutcome::Created(source) = actors.create(1141, 0, Some(file), 0)? else {
        panic!("source");
    };
    let actor = actors.get_mut(source).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(3, EVENT_SET_WORD);
    // Establish ownership for the manually seeded live clip.
    actor.animation.direct_motion_count = 1;
    actor.animation.motion_status = 2;
    let mut driver = AnimationDriver::new(AnimationLimits::default());
    let mut assets = TestAssets::with_lengths(&[(2, 200.0)]);
    assert!(driver.park(
        &mut actors,
        source,
        AnimationRequest {
            index: 2,
            slot: 3,
            behaviour: behaviour::REPLACE,
            end_frame: 200.0,
            ..Default::default()
        }
    ));
    driver.all_animation_process(&mut actors, &mut assets, 1.0)?;
    let CloneOutcome::Created(clone) = actors.create_clone(source, 0, 0x4000_00f0, 0)? else {
        panic!("clone");
    };
    let clone_counter = actors.get(clone).unwrap().anim.counter();
    let samples = assets.samples.len();
    let counted = driver.stats().poses_sampled;
    driver.all_animation_process(&mut actors, &mut assets, 1.0)?;
    assert_eq!(
        assets.samples.len() - samples,
        2,
        "source plus explicit clone evaluation; no clone-slot clock/sample"
    );
    assert_eq!(
        driver.stats().poses_sampled - counted,
        2,
        "clone evaluations are reported as real samples"
    );
    assert_eq!(actors.get(clone).unwrap().anim.counter(), clone_counter);
    assert_eq!(
        actors.get(clone).unwrap().animation.pose.rows(),
        actors.get(source).unwrap().animation.pose.rows()
    );

    // A halted source cannot reach its clone tail. Give the source metadata a
    // visible change so an unconditional final copy would fail this assertion.
    actors.get_mut(source).unwrap().halt_mask = 1;
    actors.get_mut(source).unwrap().animation.switches += 10;
    let held = actors.get(clone).unwrap().animation.clone();
    let samples = assets.samples.len();
    driver.all_animation_process(&mut actors, &mut assets, 1.0)?;
    assert_eq!(assets.samples.len(), samples);
    assert_eq!(actors.get(clone).unwrap().animation, held);
    assert_eq!(actors.get(clone).unwrap().anim.counter(), clone_counter);

    actors.get_mut(source).unwrap().halt_mask = 0;
    for detached in [false, true] {
        let actor = actors.get_mut(source).unwrap();
        actor.data_attached = !detached;
        actor.render.no_render = !detached;
        let source_clock = actor.anim.counter();
        let before = actor.animation.clone();
        let samples = assets.samples.len();
        driver.all_animation_process(&mut actors, &mut assets, 1.0)?;
        assert_eq!(actors.get(source).unwrap().anim.counter(), source_clock);
        assert_eq!(actors.get(source).unwrap().animation, before);
        assert_eq!(actors.get(clone).unwrap().animation, held);
        assert_eq!(assets.samples.len(), samples);
    }
    actors.get_mut(source).unwrap().data_attached = true;
    actors.get_mut(source).unwrap().anim.set_data_attached();
    actors.get_mut(source).unwrap().render.no_render = false;

    let samples = assets.samples.len();
    driver.all_animation_process(&mut actors, &mut assets, 0.0)?;
    assert_eq!(assets.samples.len(), samples);
    assert_eq!(actors.get(clone).unwrap().animation, held);
    driver.all_animation_process(&mut actors, &mut assets, 1.0)?;
    assert_eq!(
        actors.get(clone).unwrap().animation.switches,
        actors.get(source).unwrap().animation.switches
    );
    assert_eq!(actors.get(clone).unwrap().anim.counter(), clone_counter);
    Ok(())
}
