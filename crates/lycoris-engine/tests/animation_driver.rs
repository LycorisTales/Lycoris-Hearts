use crate::common;
use common::command;
use common::evd;
use common::selector;

use lycoris_core::{GameBuild, Tick};
use lycoris_engine::{
    actors::{ACTOR_SLOTS, Actor, ActorStore, CreateOutcome},
    animation_driver::{
        ANIM_KIND_SHIFT, ActorPose, AnimationDriver, AnimationLimits, ClipAddress, ENGINE_STAGES,
        EzProcessor, EzResolution, FieldLasting, PoseOutcome, PoseRequest, PoseSnapshot,
        ResolvedClip, StampedTransform, TRACK_NAME_BYTES, TrackMorphWrite, TrackPose,
    },
    checkpoint::SessionCheckpoint,
    complement::{AnimationRequest, ClipFacts, behaviour},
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
    PlaybackSession::start(prepared(payload), Box::new(assets), options)
}

const EVENT_SET: u32 = (5 << ANIM_KIND_SHIFT) | 2;
/// The whole word, high half included, so the mask is exercised.
const EVENT_SET_WORD: u32 = 0x0001_0000 | EVENT_SET;
/// A field set, kind 1 — the one whose motion 1 the type-6 trigger special-cases.
const FIELD_SET_WORD: u32 = 0x0001_0000 | (1 << ANIM_KIND_SHIFT) | 19;

#[test]
fn empty_animation_slot_is_consumed_and_releases_scripted_effect_life() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(command(0x20, 0x41, &[1141, 0x11, 0x10001, EVENT_SET_WORD]));
    words.extend(command(0x22, 1, &[1141]));
    words.extend(command(0x23, 0x21, &[1141, 7, 0x0300_0001, u32::MAX]));
    for _ in 0..12 {
        words.extend(command(0x0f, 0, &[]));
    }
    // Retail spell scripts end a slot-2 charge with a slot-0 request and an
    // either-animation-or-particle Life condition. An absent slot must not
    // keep that request pending forever.
    words.extend(command(0x23, 1, &[1141, 7, 0x0100_0002]));
    words.extend(command(0x35, 1, &[1141, 0x12, 0, 0]));
    for _ in 0..12 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0, 0, &[]));
    let mut session = session_with(evd(&words), TestAssets::with_lengths(&[(1, 27.0)]))?;
    session.advance(8)?;
    let actor = session.world().actors.iter().next().expect("charge effect");
    assert_eq!(actor.animation_slot(0), None);
    assert_eq!(actor.anim.running().unwrap().slot, 2);
    assert!(actor.anim.running().unwrap().loops_forever());
    session.advance(24)?;
    assert!(
        session.world().actors.iter().next().is_none(),
        "native Life must release the effect after the absent ending motion is consumed"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// The stage order
// ---------------------------------------------------------------------------

#[test]
fn repeated_ez_idle_preserves_the_counter_unless_flags_force_a_restart() -> io::Result<()> {
    for flags in [0x40, 0x41] {
        let mut words = vec![0, 0];
        words.extend(create_with_set(1141, 0, EVENT_SET_WORD));
        for _ in 0..6 {
            words.extend(command(0x23, 1, &[selector(1141, 0), flags, 11]));
            for _ in 0..12 {
                words.extend(command(0x0f, 0, &[]));
            }
        }
        for _ in 0..20 {
            words.extend(command(0x0f, 0, &[]));
        }
        words.extend(command(0, 0, &[]));
        let mut assets = TestAssets::with_lengths(&[(1, 100.0)]);
        assets.ez_idle = true;
        let mut session = session_with(evd(&words), assets)?;
        session.advance(110)?;
        let actor = session
            .world()
            .actors
            .iter()
            .next()
            .ok_or_else(|| io::Error::other("no actor"))?;
        let running = actor
            .anim
            .running()
            .ok_or_else(|| io::Error::other("Ez idle did not resolve"))?;
        assert_eq!(running.index, 1);
        assert_eq!(running.slot, 0);
        assert_eq!(running.behaviour, flags as u16 | 1);
        if flags & 1 == 0 {
            assert_eq!(actor.animation.switches, 1);
            assert!(
                actor.anim.counter() > 0.0,
                "repeated requests must leave the blend"
            );
        } else {
            assert!(actor.animation.switches > 1);
        }
    }
    Ok(())
}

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
fn missing_start_countdown_allows_stop_before_walk_endpoint() -> io::Result<()> {
    let file = lycoris_engine::placement::character_file(1141, GameBuild::Usa)
        .ok_or_else(|| io::Error::other("test character file absent"))?;
    let mut actors = ActorStore::new();
    let CreateOutcome::Created(id) = actors.create(1141, 0, Some(file), 0)? else {
        return Err(io::Error::other("actor create failed"));
    };
    let actor = actors.get_mut(id).unwrap();
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(0, FIELD_SET_WORD & 0xffff);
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
            flags: 0x40,
            play_speed: 1.0,
            pending_blend: None,
        },
        pending_blend: None,
    });
    let mut driver = AnimationDriver::new(AnimationLimits::default());
    let mut assets =
        TestAssets::with_lengths(&[(1, 100.0), (3, 12.0), (4, 12.0), (5, 7.0), (6, 7.0)]);
    driver.run(&mut actors, &mut assets, 1.0)?;
    let lasting = actors
        .get_mut(id)
        .unwrap()
        .animation
        .field_lasting
        .as_mut()
        .unwrap();
    lasting.resolution.motion = 2;
    lasting.request.request = 3;
    driver.run(&mut actors, &mut assets, 1.0)?;
    assert_eq!(actors.get(id).unwrap().anim.running().unwrap().index, 3);
    assert_eq!(actors.get(id).unwrap().anim.counter(), -4.0);
    actors
        .get_mut(id)
        .unwrap()
        .animation
        .field_lasting
        .as_mut()
        .unwrap()
        .resolution
        .motion = 1;
    // GetNext waits through the negative four-frame blend; the next admitted
    // stop consumes the missing-start exception rather than holding this walk.
    for _ in 0..4 {
        driver.run(&mut actors, &mut assets, 1.0)?;
        assert_eq!(actors.get(id).unwrap().anim.running().unwrap().index, 3);
    }
    let outgoing = actors.get(id).unwrap().anim.counter();
    assert_eq!(outgoing, 0.0);
    driver.run(&mut actors, &mut assets, 1.0)?;
    assert_eq!(actors.get(id).unwrap().anim.running().unwrap().index, 6);
    assert!(outgoing + 1.0 < 12.0);
    assert!(
        actors
            .get(id)
            .unwrap()
            .animation
            .field_pending_stop
            .is_none()
    );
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
    let mut assets = TestAssets::with_lengths(&[(1, 100.0), (3, 8.0), (4, 9.0)]);
    assets.ez_idle = true;
    let mut options = common::session_options();
    // Same single-actor fixture rule as `session_with`: no session-entry hero.
    options.policy = PlaybackPolicy {
        hero_loaded_at_entry: false,
        ..PlaybackPolicy::default()
    };
    options.checkpoints.interval = 10;
    let mut session = PlaybackSession::start(prepared(evd(&words)), Box::new(assets), options)?;
    session.advance(35)?;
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
    let seek = session.seek(Tick(35), |_| false)?;
    assert_eq!(
        seek.from,
        Tick(30),
        "restore a checkpoint with an active lasting walk"
    );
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
fn authored_field_groups_three_four_six_retain_requests_and_switch_at_table_frame() -> io::Result<()>
{
    for (ez_id, group) in [(9u8, 3u8), (10, 4), (16, 6)] {
        let target = u32::from(group) * 30 + 2;
        let mut words = vec![0, 0];
        words.extend(create_with_set(1141, 0, EVENT_SET_WORD));
        words.extend(command(0x23, 1, &[selector(1141, 0), 0x40, 1]));
        for _ in 0..6 {
            words.extend(command(0x0f, 0, &[]));
        }
        words.extend(command(
            0x23,
            1,
            &[selector(1141, 0), 0x40, u32::from(ez_id)],
        ));
        for _ in 0..20 {
            words.extend(command(0x0f, 0, &[]));
        }
        words.extend(command(0, 0, &[]));
        let mut assets = TestAssets::with_lengths(&[
            (1, 100.0),
            (2, 12.0),
            (target, 12.0),
            (target + 1, 12.0),
            (target + 2, 12.0),
        ]);
        assets.ez_idle = true;
        assets.ez_native_table = true;
        let mut session = session_with(evd(&words), assets)?;
        let mut armed_during_blend = None;
        let mut switched = None;
        let mut saw_finite_successor = false;
        for tick in 1..=32 {
            session.run()?;
            let actor = session
                .world()
                .actors
                .iter()
                .next()
                .ok_or_else(|| io::Error::other("field actor absent"))?;
            if actor
                .animation
                .field_lasting
                .is_some_and(|lasting| lasting.request.request == ez_id)
                && actor
                    .anim
                    .running()
                    .is_some_and(|running| running.index == 1)
                && armed_during_blend.is_none()
            {
                armed_during_blend = Some((tick, actor.anim.counter()));
            }
            if actor
                .anim
                .running()
                .is_some_and(|running| running.index == target + 1)
            {
                saw_finite_successor = true;
            }
            if actor
                .anim
                .running()
                .is_some_and(|running| running.index == target)
                && switched.is_none()
            {
                assert_eq!(actor.anim.counter(), -3.0, "Ez {ez_id} switch frame");
                assert_eq!(actor.anim.blend(), 3.0, "Ez {ez_id} transition row");
                assert_eq!(
                    actor.animation.field_lasting.unwrap().resolution.group,
                    group
                );
                assert_eq!(
                    actor.animation.field_lasting.unwrap().request.request,
                    ez_id
                );
                switched = Some((tick, session.last_digest().to_owned()));
            }
        }
        let (tick, digest) = switched.ok_or_else(|| {
            io::Error::other(format!(
                "Ez {ez_id} never entered authored Field group {group}"
            ))
        })?;
        let (armed_tick, armed_frame) = armed_during_blend
            .ok_or_else(|| io::Error::other("lasting row was not retained during idle blend"))?;
        assert_eq!(armed_frame, -3.0);
        assert_eq!(
            tick,
            armed_tick + 4,
            "GetNext waits until the negative blend ends"
        );
        assert!(
            saw_finite_successor,
            "physical move-start must transfer to move-one"
        );
        let actor = session.world().actors.iter().next().unwrap();
        assert_eq!(
            actor.animation.field_lasting.unwrap().resolution.group,
            group
        );
        session.seek(Tick(tick), |_| false)?;
        assert_eq!(session.last_digest(), digest);
        let actor = session.world().actors.iter().next().unwrap();
        assert_eq!(actor.anim.running().unwrap().index, target);
        assert_eq!(actor.anim.counter(), -3.0);
    }
    Ok(())
}

/// The authored zero-motion rows are no-request; malformed nonzero Battle
/// table bytes are diagnosed instead of entering the removed direct-switch
/// policy. These rows are outside the bounded request columns 1..3.
#[test]
fn authored_zero_and_malformed_ez_rows_never_direct_switch() -> io::Result<()> {
    for (ez_id, set_word) in [
        (0u8, FIELD_SET_WORD),
        (30u8, 0x0001_0000 | (3 << ANIM_KIND_SHIFT) | 1),
    ] {
        let mut words = vec![0, 0];
        words.extend(create_with_set(1141, 0, set_word));
        words.extend(command(
            0x23,
            1,
            &[selector(1141, 0), 0x40, u32::from(ez_id)],
        ));
        for _ in 0..4 {
            words.extend(command(0x0f, 0, &[]));
        }
        words.extend(command(0, 0, &[]));
        let mut assets = TestAssets::default();
        assets.ez_idle = true;
        assets.ez_native_table = true;
        let mut session = session_with(evd(&words), assets)?;
        session.advance(5)?;
        let actor = session.world().actors.iter().next().unwrap();
        assert!(actor.anim.running().is_none(), "Ez {ez_id} zero-motion row");
        assert_eq!(actor.anim.parked(), 0);
        assert!(actor.animation.field_lasting.is_none());
    }

    let mut words = vec![0, 0];
    words.extend(create_with_set(
        1141,
        0,
        0x0001_0000 | (3 << ANIM_KIND_SHIFT) | 1,
    ));
    words.extend(command(0x23, 1, &[selector(1141, 0), 0x40, 40]));
    for _ in 0..4 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0, 0, &[]));
    let mut assets = TestAssets::default();
    assets.ez_native_table = true;
    let mut options = common::session_options();
    options.policy = PlaybackPolicy {
        hero_loaded_at_entry: false,
        accuracy: lycoris_engine::accuracy::AccuracyPolicy::Preview,
        ..PlaybackPolicy::default()
    };
    let mut session = PlaybackSession::start(prepared(evd(&words)), Box::new(assets), options)?;
    session.advance(5)?;
    let actor = session.world().actors.iter().next().unwrap();
    assert!(actor.anim.running().is_none());
    assert_eq!(actor.anim.parked(), 0);
    assert!(actor.animation.field_lasting.is_none());
    assert!(
        session
            .diagnostics()
            .iter()
            .any(|event| event.code == "session.animation.ez_unresolved"),
        "out-of-table alias must be visibly diagnosed"
    );
    Ok(())
}

#[test]
fn a_stronger_field_group_replaces_a_positive_counter_on_the_next_run() -> io::Result<()> {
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

    // Establish ownership for the manually seeded live clip.
    actor.animation.direct_motion_count = 1;
    actor.animation.motion_status = 2;
    let mut driver = AnimationDriver::new(AnimationLimits::default());
    assert!(driver.park(
        &mut actors,
        id,
        AnimationRequest {
            // Field motion 3 in group 2.
            index: 63,
            slot: 0,
            behaviour: behaviour::REPLACE | behaviour::POSITION_DIFFER,
            end_frame: 100.0,
            ..AnimationRequest::default()
        }
    ));
    let mut assets = TestAssets::with_lengths(&[(63, 100.0), (34, 100.0)]);
    driver.run(&mut actors, &mut assets, 1.0)?;
    driver.run(&mut actors, &mut assets, 1.0)?;
    assert_eq!(actors.get(id).map(|actor| actor.anim.counter()), Some(1.0));

    if let Some(actor) = actors.get_mut(id) {
        // Transfer this fixture to its field request owner.
        actor.animation.direct_motion_count = 0;
        actor.animation.motion_status = 1;
        actor.animation.field_lasting = Some(FieldLasting {
            resolution: EzResolution {
                processor: EzProcessor::Field,
                motion: 2,
                group: 1,
                index: 32,
                set: FIELD_SET_WORD & 0xffff,
                slot: 0,
            },
            request: lycoris_engine::complement::EzRequest {
                request: 3,
                flags: 0x46,
                pending_blend: None,
                play_speed: 1.0,
            },
            pending_blend: None,
        });
    }

    driver.run(&mut actors, &mut assets, 1.0)?;
    let actor = actors
        .get(id)
        .ok_or_else(|| io::Error::other("actor absent after group change"))?;
    let running = actor
        .anim
        .running()
        .ok_or_else(|| io::Error::other("stronger field group did not start"))?;
    assert_eq!((running.index, running.slot), (34, 0));
    assert_eq!(running.behaviour & behaviour::REPLACE, behaviour::REPLACE);
    assert_eq!(actor.anim.counter(), -4.0);
    assert_eq!(actor.anim.parked(), 0);
    Ok(())
}

#[test]
fn a_no_request_move_arrival_enters_the_authored_stop_table() -> io::Result<()> {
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
    actor.animation.field_lasting = Some(FieldLasting {
        resolution: EzResolution {
            processor: EzProcessor::Field,
            motion: 2,
            group: 0,
            index: 3,
            set: FIELD_SET_WORD & 0xffff,
            slot: 0,
        },
        request: lycoris_engine::complement::EzRequest {
            request: 3,
            play_speed: 1.0,
            flags: 0x46,
            pending_blend: None,
        },
        pending_blend: None,
    });
    let mut driver = AnimationDriver::new(AnimationLimits::default());
    assert!(driver.park(
        &mut actors,
        id,
        AnimationRequest {
            index: 3,
            slot: 0,
            behaviour: 0x47,
            end_frame: 100.0,
            ..AnimationRequest::default()
        }
    ));
    let mut assets = TestAssets::with_lengths(&[(1, 100.0), (3, 100.0)]);
    driver.run(&mut actors, &mut assets, 1.0)?;

    assert!(driver.field_move_arrival(&mut actors, &mut assets, id)?);
    let actor = actors
        .get(id)
        .ok_or_else(|| io::Error::other("actor absent"))?;
    assert_eq!(
        actor
            .animation
            .field_lasting
            .map(|lasting| lasting.resolution.motion),
        Some(1)
    );
    assert_eq!(
        actor.anim.next_parked().map(|request| request.index),
        Some(1)
    );
    driver.run(&mut actors, &mut assets, 1.0)?;
    assert_eq!(
        actors
            .get(id)
            .and_then(|actor| actor.anim.running())
            .map(|request| request.index),
        Some(1)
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
fn a_field_motion_finished_chain_transition_remains_a_hard_cut() -> io::Result<()> {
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
    // Establish ownership for the manually seeded live clip.
    actor.animation.direct_motion_count = 1;
    actor.animation.motion_status = 2;
    let mut driver = AnimationDriver::new(AnimationLimits::default());
    assert!(driver.park(
        &mut actors,
        id,
        AnimationRequest {
            index: 3,
            slot: 0,
            behaviour: behaviour::REPLACE | behaviour::POSITION_DIFFER,
            repeats: 0,
            end_frame: 3.0,
            ..AnimationRequest::default()
        }
    ));
    let mut assets = TestAssets::with_lengths(&[(3, 3.0), (4, 3.0)]);
    driver.run(&mut actors, &mut assets, 1.0)?;
    if let Some(actor) = actors.get_mut(id) {
        // Transfer this fixture to its field request owner.
        actor.animation.direct_motion_count = 0;
        actor.animation.motion_status = 1;
        actor.animation.field_lasting = Some(FieldLasting {
            resolution: EzResolution {
                processor: EzProcessor::Field,
                motion: 2,
                group: 0,
                index: 3,
                set: FIELD_SET_WORD & 0xffff,
                slot: 0,
            },
            request: lycoris_engine::complement::EzRequest {
                request: 3,
                flags: 0,
                pending_blend: None,
                play_speed: 1.0,
            },
            pending_blend: None,
        });
    }

    for _ in 0..3 {
        driver.run(&mut actors, &mut assets, 1.0)?;
    }
    let actor = actors
        .get(id)
        .ok_or_else(|| io::Error::other("actor absent after field transition"))?;
    let running = actor
        .anim
        .running()
        .ok_or_else(|| io::Error::other("field successor did not start"))?;
    assert_eq!((running.slot, running.index), (0, 4));
    assert_eq!(actor.anim.blend(), 0.0);
    assert_eq!(actor.anim.counter(), 0.0);
    assert_eq!(actor.animation.blends, 0);
    Ok(())
}

#[test]
fn modelling_load_installs_the_selected_default_animation_kind() -> io::Result<()> {
    for (second, expected) in [
        (0, None),
        (1, Some(0x403)),
        (2, Some(0xc03)),
        (3, Some(0x1403)),
    ] {
        let mut words = vec![0, 0];
        words.extend(command(
            0x20,
            1,
            &[selector(1141, 0), 0x21, 3 | (second << 8), EVENT_SET_WORD],
        ));
        words.extend(command(0, 0, &[]));
        let mut session = session_with(evd(&words), TestAssets::default())?;
        session.advance(4)?;
        let actor = session
            .world()
            .actors
            .iter()
            .next()
            .ok_or_else(|| io::Error::other("no actor"))?;
        assert_eq!(actor.animation_slot(0), expected);
        assert_eq!(actor.animation_slot(3), Some(EVENT_SET));
    }
    Ok(())
}

#[test]
fn unchanged_modelling_returns_before_changing_default_animation_kind() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create_with_set(1141, 0, EVENT_SET_WORD));

    words.extend(command(0x20, 1, &[selector(1141, 0), 1, 0x201]));
    words.extend(command(0, 0, &[]));
    let mut session = session_with(evd(&words), TestAssets::default())?;
    session.advance(5)?;
    let actor = session
        .world()
        .actors
        .iter()
        .next()
        .ok_or_else(|| io::Error::other("no actor"))?;
    assert_eq!(actor.animation_slot(0), Some(0x401));
    assert_eq!(actor.animation_slot(3), Some(EVENT_SET));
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

#[test]
fn model_zero_detaches_model_and_status_but_keeps_default_slot() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(command(0x20, 1, &[selector(1141, 0), 0x201, 0x101, 0x1801]));
    words.extend(command(0x20, 1, &[selector(1141, 0), 1, 0x100]));
    words.extend(command(0, 0, &[]));
    let mut session = session_with(evd(&words), TestAssets::default())?;
    session.advance(5)?;
    let actor = session
        .world()
        .actors
        .iter()
        .next()
        .ok_or_else(|| io::Error::other("no actor"))?;
    assert_eq!(actor.animation_slot(0), Some(0x401));
    assert_eq!(actor.animation_slot(7), None);
    assert_eq!(actor.modelling_selector, Some(0));
    assert!(!actor.data_attached);
    Ok(())
}

#[test]
fn explicit_slot_zero_load_follows_and_overrides_the_model_default() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(command(0x20, 1, &[selector(1141, 0), 5, 0x101, 0x1407]));
    words.extend(command(0, 0, &[]));
    let mut session = session_with(evd(&words), TestAssets::default())?;
    session.advance(4)?;
    let actor = session
        .world()
        .actors
        .iter()
        .next()
        .ok_or_else(|| io::Error::other("no actor"))?;
    assert_eq!(actor.animation_slot(0), Some(0x1407));
    Ok(())
}

#[test]
fn the_animation_stage_order_is_explicit_and_matches_the_submanager_priorities() -> io::Result<()> {
    use lycoris_engine::animation_driver::AnimationStage::*;
    assert_eq!(
        ENGINE_STAGES,
        [
            AllAnimationProcess,
            Move,
            Rotate,
            HeadLookStep,
            HeadLookApply,
            Collision,
            Differ,
            Dynamics,
            Particles,
        ]
    );
    // The three ported managers appear in the same relative order the overlay's
    // priority table puts them in.
    let priorities = lycoris_engine::movement::SUBMANAGER_ORDER;
    let index_of = |symbol: &str| priorities.iter().position(|row| row.0 == symbol);
    let move_at = index_of("chara move manager");
    let option_at = index_of("chara option manager");
    let collision_at = index_of("chr collision manager");
    let differ_at = index_of("chara reflect differ");
    assert!(move_at < option_at);
    assert!(option_at < collision_at);
    assert!(collision_at < differ_at);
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

#[test]
fn an_absent_clip_member_is_refused_and_leaves_the_ring() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create_with_set(1141, 0, EVENT_SET_WORD));
    words.extend(animate(1141, 0, 1, 3, 7));
    for _ in 0..4 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0x00, 0, &[]));
    // The provider knows nothing about index 7.
    let mut session = session_with(evd(&words), TestAssets::with_lengths(&[(2, 4.0)]))?;
    session.advance(6)?;
    let stats = lycoris_engine::session::animation_stats(session.world());
    assert_eq!(stats.parked, 1);
    assert_eq!(stats.switches, 0);

    assert_eq!(stats.clips_unresolved, 1);
    assert_eq!(stats.clips_substituted, 0);
    let actor = session
        .world()
        .actors
        .iter()
        .next()
        .ok_or_else(|| io::Error::other("no actor"))?;
    assert_eq!(actor.anim.parked(), 0, "the refused block left the ring");
    assert!(actor.anim.running().is_none());
    assert!(
        session
            .diagnostics()
            .iter()
            .any(|event| event.code == "session.animation.clip_refused_absent")
    );
    Ok(())
}

#[test]
fn an_absent_move_start_is_substituted_by_the_authored_move_one() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create_with_set(1141, 0, FIELD_SET_WORD));
    // Slot 3 carries the field-basic set; ask for motion 2, group 0.
    words.extend(animate(1141, 0, 1, 3, 2));
    for _ in 0..4 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0x00, 0, &[]));

    let mut session = session_with(evd(&words), TestAssets::with_lengths(&[(3, 4.0), (4, 4.0)]))?;
    session.advance(6)?;
    let stats = lycoris_engine::session::animation_stats(session.world());
    assert_eq!(stats.clips_substituted, 1);
    assert_eq!(stats.clips_unresolved, 0);
    assert_eq!(stats.switches, 1, "the substituted clip really switched in");
    let actor = session
        .world()
        .actors
        .iter()
        .next()
        .ok_or_else(|| io::Error::other("no actor"))?;
    let running = actor
        .anim
        .running()
        .ok_or_else(|| io::Error::other("nothing running"))?;
    assert_eq!(running.index, 3, "motion 3 of the same group");
    assert_eq!(running.blend, 4.0, "0x002D97EC writes four blend frames");
    assert!(
        session
            .diagnostics()
            .iter()
            .any(|event| event.code == "session.animation.no_motion_substituted")
    );
    Ok(())
}

#[test]
fn an_absent_move_two_falls_back_to_move_one_without_a_new_blend() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create_with_set(1141, 0, FIELD_SET_WORD));
    words.extend(animate(1141, 0, 1, 3, 4));
    for _ in 0..4 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0x00, 0, &[]));
    // Move start (2) and move 1 (3) exist; move 2 (4) does not, which is the
    // `& 3 == 2` presence the source tests.
    let mut session = session_with(evd(&words), TestAssets::with_lengths(&[(2, 4.0), (3, 4.0)]))?;
    let mut saw_substitution = false;
    for _ in 0..6 {
        session.run()?;
        if let Some(running) = session
            .world()
            .actors
            .iter()
            .next()
            .and_then(|actor| actor.anim.running())
        {
            assert_eq!(running.index, 3);
            assert_eq!(running.blend, 0.0, "this arm does not rewrite the blend");
            saw_substitution = true;
        }
    }
    assert!(saw_substitution);
    let stats = lycoris_engine::session::animation_stats(session.world());
    assert_eq!(stats.clips_substituted, 1);
    assert_eq!(stats.clips_unresolved, 0);
    let actor = session
        .world()
        .actors
        .iter()
        .next()
        .ok_or_else(|| io::Error::other("no actor"))?;
    assert!(
        actor.anim.running().is_none(),
        "finite replacement retires at the native main tail"
    );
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

#[test]
fn a_hard_cut_stamps_no_complement_point() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create_with_set(1141, 0, EVENT_SET_WORD));
    words.extend(animate(1141, 0, 1, 3, 2));
    for _ in 0..3 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(animate(1141, 0, 1, 3, 4));
    for _ in 0..6 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0x00, 0, &[]));
    let mut session = session_with(
        evd(&words),
        TestAssets::with_lengths(&[(2, 60.0), (4, 60.0)]),
    )?;
    session.advance(10)?;
    let actor = session
        .world()
        .actors
        .iter()
        .next()
        .ok_or_else(|| io::Error::other("no actor"))?;
    assert_eq!(actor.anim.serial(), 0, "no complement point was stamped");
    assert_eq!(actor.anim.blend(), 0.0);
    let stats = lycoris_engine::session::animation_stats(session.world());
    assert_eq!(stats.switches, 2);
    assert_eq!(stats.complement_blends, 0);
    assert_eq!(stats.blended_ticks, 0);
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

/// No running clip contributes sampled tracks or transform overrides. Prepared
/// renderer state publishes independently, without fabricating animation stores
/// that would overwrite the model's authored values.
#[test]
fn an_actor_with_no_clip_publishes_only_retained_model_state() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create_with_set(1141, 0, EVENT_SET_WORD));
    for _ in 0..3 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0x00, 0, &[]));
    let mut assets = TestAssets::with_lengths(&[(2, 60.0)]);
    assets.full_hierarchy = true;
    let mut session = session_with(evd(&words), assets)?;
    session.advance(5)?;
    let latest = session
        .history()
        .newest_tick()
        .ok_or_else(|| io::Error::other("nothing published"))?;
    let snapshot = session
        .history()
        .peek(latest)
        .ok_or_else(|| io::Error::other("tick not retained"))?;
    assert_eq!(snapshot.actors.len(), 1);
    let actor = session
        .world()
        .actors
        .iter()
        .next()
        .ok_or_else(|| io::Error::other("no actor"))?;
    assert_eq!(actor.number, 1141);
    assert!(actor.anim.running().is_none());
    assert!(actor.animation.clip.is_none());
    let model = actor
        .animation
        .colours
        .as_ref()
        .ok_or_else(|| io::Error::other("no prepared renderer state"))?;
    assert_eq!(model.layout.nodes.len(), TRACKS);
    assert_eq!(snapshot.poses.len(), 1);
    let pose = &snapshot.poses[0];
    assert_eq!(pose.actor, actor.id);
    assert!(pose.clip.is_none());
    assert!(pose.tracks.is_empty());
    assert!(pose.tracks.local_transforms().is_empty());
    let renderers = pose
        .object_colours
        .as_ref()
        .ok_or_else(|| io::Error::other("renderer state was not published"))?;
    assert_eq!(renderers.len(), TRACKS);
    for (renderer, expected) in renderers.iter().zip(TRACK_NAMES) {
        assert_eq!(&renderer.name[..expected.len()], expected);
        assert!(renderer.persistence_flags_59d.is_some());
        assert!(!renderer.value_written);
    }
    assert_eq!(
        lycoris_engine::session::animation_stats(session.world()).poses_sampled,
        0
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
    // And the seek the session performs reproduces the digest uninterrupted
    // execution published at that tick — with the animation state in the
    // digest, so a seek into a blend has to reproduce the blended pose too.
    let report = session.seek(Tick(8), |_| false)?;
    assert_eq!(report.digest, digest_at_capture);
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

#[test]
fn a_forever_looping_clip_does_not_hold_a_type_six_trigger() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create_with_set(1141, 0, EVENT_SET_WORD));
    // Argument bit 5 carries the repeat count: -1, loop for ever.
    words.extend(command(
        0x23,
        0x01 | 0x20,
        &[selector(1141, 0), 1, (4u32 << 24) | 2, 0xFFFF_FFFF],
    ));
    words.extend(command(0x0f, 0, &[]));
    words.extend(wait_trigger(6, 0x0001, selector(1141, 0)));
    words.extend(command(0x0f, 0, &[]));
    words.extend(command(0x00, 0, &[]));
    let mut session = session_with(evd(&words), TestAssets::with_lengths(&[(2, 5.0)]))?;
    let mut ticks = 0u64;
    for _ in 0..30 {
        let outcome = session.run()?;
        ticks = outcome.tick.0;
        if outcome.finished {
            break;
        }
    }
    assert!(
        ticks <= 8,
        "the forever-looping clip held the wait for {ticks} ticks"
    );
    let actor = session
        .world()
        .actors
        .iter()
        .next()
        .ok_or_else(|| io::Error::other("no actor"))?;
    assert!(
        actor
            .anim
            .running()
            .is_some_and(|block| block.loops_forever())
    );
    Ok(())
}

#[test]
fn field_motion_one_releases_as_soon_as_its_blend_ends() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create_with_set(1141, 0, FIELD_SET_WORD));
    words.extend(animate(1141, 0, 1, 3, 1));
    words.extend(command(0x0f, 0, &[]));
    words.extend(wait_trigger(6, 0x0001, selector(1141, 0)));
    words.extend(command(0x0f, 0, &[]));
    words.extend(command(0x00, 0, &[]));
    let mut session = session_with(evd(&words), TestAssets::with_lengths(&[(1, 300.0)]))?;
    let mut ticks = 0u64;
    for _ in 0..30 {
        let outcome = session.run()?;
        ticks = outcome.tick.0;
        if outcome.finished {
            break;
        }
    }
    assert!(
        ticks <= 8,
        "field motion 1 held the wait for {ticks} ticks despite not blending"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Storage
// ---------------------------------------------------------------------------

/// Plan section 3: reusable contiguous animation state, no per-tick allocation.
/// A tick that keeps playing the same clip refills the same rows; a second
/// `prepare` at the same track count keeps the buffers and only clears.
#[test]
fn the_pose_store_is_reused_in_place() -> io::Result<()> {
    let mut pose = ActorPose::default();
    pose.prepare(TRACKS)?;
    let first = pose.rows().as_ptr();
    if let Some(row) = pose.row_mut(0) {
        row.position = Some([1.0, 2.0, 3.0]);
    }
    pose.prepare(TRACKS)?;
    assert_eq!(pose.rows().as_ptr(), first, "the buffer was reallocated");
    assert_eq!(pose.row(0).and_then(|row| row.position), None);
    assert_eq!(pose.len(), TRACKS);
    let mut snapshot = PoseSnapshot::default();
    snapshot.prepare(TRACKS)?;
    let mut applied = PoseSnapshot::default();
    applied.prepare(TRACKS)?;
    if let Some(row) = pose.row_mut(1) {
        row.rotation = Some([0.0, 0.5, 0.0, 1.0]);
    }
    applied.apply_pose(&pose);
    snapshot.copy_from(&applied)?;
    assert_eq!(
        snapshot.point(1).map(|point| point.rotation),
        Some([0.0, 0.5, 0.0, 1.0])
    );
    assert!(snapshot.point(1).is_some_and(|point| point.stamped));
    assert!(!snapshot.point(0).is_some_and(|point| point.stamped));
    // A mismatched copy is refused rather than silently truncating.
    let mut wrong = PoseSnapshot::default();
    wrong.prepare(TRACKS + 1)?;
    assert!(wrong.copy_from(&applied).is_err());
    Ok(())
}

#[test]
fn complement_snapshot_is_node_keyed_across_different_track_layouts() -> io::Result<()> {
    use lycoris_engine::dynamics::NodeChannels;

    let names = [named("root"), named("arm"), named("cape")];
    let authored = [
        authored_node([1.0, 2.0, 3.0]),
        authored_node([4.0, 5.0, 6.0]),
        authored_node([7.0, 8.0, 9.0]),
    ];
    let mut applied = PoseSnapshot::default();
    let mut frozen = PoseSnapshot::default();
    applied.prepare_nodes(&names, &authored)?;
    frozen.prepare_nodes(&names, &authored)?;

    let mut outgoing = ActorPose::default();
    outgoing.prepare(2)?;
    outgoing.set_name(0, b"arm");
    outgoing.set_name(1, b"root");
    if let Some(row) = outgoing.row_mut(0) {
        row.position = Some([40.0, 50.0, 60.0]);
    }
    applied.apply_pose(&outgoing);
    frozen.copy_from(&applied)?;

    let mut incoming = ActorPose::default();
    incoming.prepare(3)?;
    incoming.set_name(0, b"cape");
    incoming.set_name(1, b"root");
    incoming.set_name(2, b"arm");
    assert_eq!(
        frozen.point(1).map(|point| point.position),
        Some([40.0, 50.0, 60.0])
    );
    assert_eq!(
        frozen.point(2).map(|point| point.position),
        Some([7.0, 8.0, 9.0])
    );
    assert_eq!(
        frozen.node_named(incoming.name(2).unwrap_or_default()),
        Some(1)
    );

    fn named(value: &str) -> [u8; TRACK_NAME_BYTES] {
        let mut out = [0; TRACK_NAME_BYTES];
        let bytes = value.as_bytes();
        out[..bytes.len()].copy_from_slice(bytes);
        out
    }
    fn authored_node(position: [f32; 3]) -> NodeChannels {
        NodeChannels {
            position,
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            pivot: lycoris_engine::dynamics::IDENTITY,
            runtime_root: false,
        }
    }
    Ok(())
}

#[test]
fn auto_complement_snapshots_the_previous_runs_dynamics_result() -> io::Result<()> {
    use lycoris_engine::dynamics::NodeChannels;

    let mut root_name = [0; TRACK_NAME_BYTES];
    root_name[..4].copy_from_slice(b"root");
    let mut hair_name = [0; TRACK_NAME_BYTES];
    hair_name[..8].copy_from_slice(b"hair-tip");
    let names = [root_name, hair_name];
    let authored = [
        NodeChannels {
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            pivot: lycoris_engine::dynamics::IDENTITY,
            runtime_root: false,
        },
        NodeChannels {
            position: [0.0, 10.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            pivot: lycoris_engine::dynamics::IDENTITY,
            runtime_root: false,
        },
    ];
    let mut applied = PoseSnapshot::default();
    let mut frozen = PoseSnapshot::default();
    applied.prepare_nodes(&names, &authored)?;
    frozen.prepare_nodes(&names, &authored)?;
    let solved_position = [4.0, 7.0, -2.0];
    let solved_rotation = [0.0, 0.5, 0.0, 0.866_025_4];
    assert!(applied.apply_dynamics_node(1, solved_position, solved_rotation));
    frozen.copy_from(&applied)?;
    let point = frozen
        .point(1)
        .ok_or_else(|| io::Error::other("missing frozen hair node"))?;
    assert_eq!(point.position, solved_position);
    assert_eq!(point.rotation, solved_rotation);
    assert!(point.stamped);
    Ok(())
}

/// `playback-session.md` section 8 open item (d): the sampled pose and **both**
/// complement snapshots are heap buffers hanging off the actor, and the byte
/// accounting saw none of them — an actor was costed at `size_of::<Actor>()`,
/// which is the pointer trio and nothing they point at.
///
/// [`Actor::retained_bytes`] is the single per-type figure that does see them,
/// and it is **capacity**-based: a store that prepared for a large package goes
/// on paying for it after a `clear`, which is the whole point of a reusable
/// buffer and exactly the memory a budget must not be blind to.
#[test]
fn a_sized_pose_is_charged_to_the_actor_and_to_its_store() -> io::Result<()> {
    let mut actors = ActorStore::new();
    // The 196 slots are allocated in full at construction and never shrink, so
    // an empty store already costs the whole array — which the figure this
    // replaces (`live() * size_of::<Actor>()`) reported as zero.
    assert!(actors.retained_bytes() >= ACTOR_SLOTS * std::mem::size_of::<Actor>());
    let id = match actors.create(1141, 0, None, 0)? {
        CreateOutcome::Created(id) => id,
        other => return Err(io::Error::other(format!("unexpected create: {other:?}"))),
    };
    let created = actors.retained_bytes();
    // `head-look.md`'s integration contract item 1 requires one
    // `NodeOverrides::with_capacity(..)` per character, reserved at creation so
    // that `reset()` keeps the buffers and no tick allocates. That fixed
    // reservation is the only heap a fresh actor owns.
    let override_bytes = lycoris_engine::head_look::MAX_JOINTS
        * (std::mem::size_of::<(u32, [f32; 4])>()
            + std::mem::size_of::<lycoris_engine::head_look::PositionAxis>());
    assert_eq!(
        actors.get(id).map(Actor::retained_bytes),
        Some(override_bytes),
        "a created actor owns no animation buffer until one is sized"
    );

    // Size the three buffers exactly as the first sample of a clip does.
    {
        let actor = actors
            .get_mut(id)
            .ok_or_else(|| io::Error::other("no actor"))?;
        actor.animation.pose.prepare(TRACKS)?;
        actor.animation.applied.prepare(TRACKS)?;
        actor.animation.complement.prepare(TRACKS)?;
    }
    let pose_bytes = TRACKS * (std::mem::size_of::<TrackPose>() + TRACK_NAME_BYTES);
    let snapshot_entry_bytes = TRACKS * std::mem::size_of::<StampedTransform>();
    let actor = actors.get(id).ok_or_else(|| io::Error::other("no actor"))?;
    assert_eq!(actor.animation.pose.retained_bytes(), pose_bytes);
    let snapshot_bytes = actor.animation.applied.retained_bytes();
    let object_field_size =
        std::mem::size_of_val(&actor.animation.applied.object_fields(0).unwrap());
    assert!(snapshot_bytes >= snapshot_entry_bytes + TRACKS * object_field_size);
    assert_eq!(
        (snapshot_bytes - snapshot_entry_bytes) % object_field_size,
        0
    );
    assert_eq!(actor.animation.complement.retained_bytes(), snapshot_bytes);
    assert_eq!(
        actor.retained_bytes(),
        pose_bytes + 2 * snapshot_bytes + override_bytes,
        "the pose, both complement snapshots and the head-look override buffers, counted once each"
    );
    assert_eq!(
        actors.retained_bytes() - created,
        pose_bytes + 2 * snapshot_bytes,
        "the store charges exactly what the actor now owns"
    );

    // A cleared pose has released nothing, and the figure says so.
    {
        let actor = actors
            .get_mut(id)
            .ok_or_else(|| io::Error::other("no actor"))?;
        actor.animation.pose.clear();
    }
    assert_eq!(
        actors.get(id).and_then(|actor| {
            (actor.animation.pose.retained_bytes() == pose_bytes).then_some(actor.retained_bytes())
        }),
        Some(pose_bytes + 2 * snapshot_bytes + override_bytes),
        "clear() keeps every byte, so the budget must keep counting them"
    );
    Ok(())
}

/// The same accounting where it is spent: a checkpoint captured before the
/// stage has sampled anything and one captured after differ by exactly the
/// actor store's growth, and that growth is the pose rows and the two snapshots
/// a seek into a blend has to restore.
#[test]
fn a_checkpoints_recorded_size_grows_when_a_pose_is_sampled() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create_with_set(1141, 0, EVENT_SET_WORD));
    // One idle Run, so the actor is live and no clip has been asked for yet.
    words.extend(command(0x0f, 0, &[]));
    words.extend(animate(1141, 0, 1, 3, 2));
    for _ in 0..8 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0x00, 0, &[]));
    let mut session = session_with(evd(&words), TestAssets::with_lengths(&[(2, 60.0)]))?;
    session.advance(2)?;
    assert!(
        session
            .world()
            .actors
            .iter()
            .all(|actor| actor.animation.pose.is_empty()),
        "nothing has been sampled yet"
    );
    let before = SessionCheckpoint::capture(
        session.generation(),
        session.interpreter(),
        session.world(),
        session.last_digest(),
    );

    session.advance(8)?;
    assert!(
        session
            .world()
            .actors
            .iter()
            .any(|actor| !actor.animation.pose.is_empty()),
        "the switch was taken and a pose sampled"
    );
    let after = SessionCheckpoint::capture(
        session.generation(),
        session.interpreter(),
        session.world(),
        session.last_digest(),
    );

    let growth = after
        .retained_bytes()
        .checked_sub(before.retained_bytes())
        .ok_or_else(|| io::Error::other("a sampled pose made the checkpoint smaller"))?;
    assert_eq!(
        growth,
        after.world.actors.retained_bytes() - before.world.actors.retained_bytes(),
        "the whole difference is the actor store's owned buffers"
    );
    assert!(
        growth
            >= TRACKS
                * (std::mem::size_of::<TrackPose>()
                    + TRACK_NAME_BYTES
                    + 2 * std::mem::size_of::<StampedTransform>()),
        "the pose rows and both snapshots are inside the recorded size: {growth}"
    );
    Ok(())
}

#[test]
fn a_clip_address_is_the_engines_own_vfs_form() -> io::Result<()> {
    let address = ClipAddress {
        disk: lycoris_core::DiskIndex(1207),
        set: (1 << ANIM_KIND_SHIFT) | 1,
        index: 1,
        slot: 0,
    };
    assert_eq!(address.kind(), 1);
    assert_eq!(address.entry(), 1);
    assert_eq!(address.member(), 2);
    // The address combines the package, set entry, and clip member.
    assert_eq!(address.to_string(), "1207#1.1/2");
    let event = ClipAddress {
        disk: lycoris_core::DiskIndex(1651),
        set: EVENT_SET,
        index: 3,
        slot: 3,
    };
    assert_eq!(event.to_string(), "1651#5.2/6");
    Ok(())
}

/// A driver holds no per-actor state: everything a checkpoint must carry lives
/// on the actor. What lives on the driver is the reporting, which a restore
/// deliberately does not touch.
#[test]
fn the_driver_holds_only_reporting_state() -> io::Result<()> {
    let mut driver = AnimationDriver::new(AnimationLimits::default());
    let mut actors = ActorStore::new();
    let outcome = actors.create(1141, 0, None, 0)?;
    let id = match outcome {
        lycoris_engine::actors::CreateOutcome::Created(id) => id,
        other => return Err(io::Error::other(format!("unexpected create: {other:?}"))),
    };
    assert!(driver.park(
        &mut actors,
        id,
        AnimationRequest {
            index: 2,
            slot: 3,
            behaviour: behaviour::REPLACE,
            ..AnimationRequest::default()
        }
    ));
    assert_eq!(driver.stats().parked, 1);
    // The block is on the actor, not in the driver.
    assert_eq!(
        actors.get(id).map(|actor| actor.anim.parked()),
        Some(1usize)
    );
    // A park the ring refuses is reported, not silently dropped.
    assert!(!driver.park(
        &mut actors,
        id,
        AnimationRequest {
            index: 0,
            slot: 3,
            ..AnimationRequest::default()
        }
    ));
    assert!(
        driver
            .diagnostics()
            .iter()
            .any(|event| event.code() == "session.animation.park_refused")
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Engine evidence — the Jack savestate
// ---------------------------------------------------------------------------

#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES"]
fn jacks_parked_and_active_clips_reproduce() -> io::Result<()> {
    let memory = crate::common::references::read("scene-animation/eeMemory.bin")?;
    let mut hash = lycoris_core::sha256::Sha256::new();
    hash.update(&memory);
    assert_eq!(
        hash.finish_hex(),
        "d099fe6db22b910a9420b56fcbb59e261f9210b9f58d9f3852fe6e01a638a66a",
        "use the registered original Jack EE memory extraction"
    );
    let word = |address: usize| -> io::Result<u32> {
        let bytes = memory
            .get(address..address + 4)
            .ok_or_else(|| io::Error::other("native animation word outside EE memory"))?;
        Ok(u32::from_le_bytes(bytes.try_into().unwrap()))
    };
    let float = |address| word(address).map(f32::from_bits);
    let native = 0x0073_3550;
    let running_word = word(native + 0xc0)?;
    let behavior_word = word(native + 0xc4)?;
    let end_frame = float(native + 0xd0)?;
    let counter = float(native + 0x98)?;
    let blend = float(native + 0xd8)?;
    let native_cursors = word(native + 0x2f0)?;
    let cursors = (
        (native_cursors & 0xffff) as usize,
        (native_cursors >> 16) as usize,
    );
    let parked = word(native + 0xa0 + cursors.0 * 4)? as usize;
    let queued_word = word(parked)?;
    assert_eq!(
        (
            running_word,
            behavior_word,
            end_frame,
            counter,
            blend,
            cursors
        ),
        (0x0300_0001, 0x000c_0001, 120.0, 40.0, 0.0, (1, 2))
    );
    assert_eq!((queued_word, word(parked + 8)?), (0x0300_0014, u32::MAX));
    // C0's high byte is the native zero-based slot itself, not slot+1.
    let slot = (running_word >> 24) as u8;
    let index = running_word & 0x00ff_ffff;
    assert_eq!(
        word(native + 0x18 + usize::from(slot) * 16)? & 0xffff,
        0x149a
    );
    let mut actors = ActorStore::new();
    let id = match actors.create(1, 0, None, 0)? {
        lycoris_engine::actors::CreateOutcome::Created(id) => id,
        other => return Err(io::Error::other(format!("unexpected create: {other:?}"))),
    };
    let mut driver = AnimationDriver::new(AnimationLimits::default());
    let actor = actors.get_mut(id).unwrap();
    assert_ne!(
        word(native)?,
        0,
        "reference animation has an attached handler"
    );
    actor.data_attached = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(slot, word(native + 0x18 + usize::from(slot) * 16)? & 0xffff);
    let running = AnimationRequest {
        index,
        slot,
        behaviour: (behavior_word & 0xffff) as u16,
        repeats: word(native + 0xc8)? as i32,
        start_frame: float(native + 0xcc)?,
        end_frame,
        play_speed: float(native + 0xd4)?,
        blend,
        context: Default::default(),
    };
    assert!(driver.park(&mut actors, id, running));
    // The parked block: `+0x18 = 0.0`, a hard cut, and no replace bit so it
    // waits for the running clip's end.
    assert!(driver.park(
        &mut actors,
        id,
        AnimationRequest {
            index: queued_word & 0x00ff_ffff,
            slot: (queued_word >> 24) as u8,
            behaviour: word(parked + 4)? as u16,
            repeats: word(parked + 8)? as i32,
            start_frame: float(parked + 0x0c)?,
            end_frame: float(parked + 0x10)?,
            play_speed: float(parked + 0x14)?,
            blend: float(parked + 0x18)?,
            ..AnimationRequest::default()
        }
    ));
    let actor = actors
        .get_mut(id)
        .ok_or_else(|| io::Error::other("no actor"))?;

    let state = actor.anim.advance(1.0);
    let arm = match state {
        lycoris_engine::complement::TickState::Switch(arm) => arm,
        other => {
            return Err(io::Error::other(format!(
                "expected a switch, got {other:?}"
            )));
        }
    };
    let facts = ClipFacts {
        length: end_frame,
        root_position_type: Some(1),
        root_rotation_type: Some(3),
        root_velocity: [0.0; 3],
        had_controller: false,
    };
    let outcome = actor.anim.switch(arm, &facts, 1.0)?;
    assert_eq!(outcome.blend, blend, "both clips are hard cuts");
    assert!(!outcome.stamp_complement);
    assert_eq!(actor.anim.end_frame(), Some(end_frame));
    // Cursors 1 and 2: one block taken, two ever written.
    assert_eq!(actor.anim.cursors(), cursors);
    assert_eq!(actor.anim.parked(), 1);
    // The counter reaches 40.0 in forty Runs at the register-default play speed.
    for _ in 0..40 {
        actor.anim.advance(1.0);
    }
    assert!(
        (actor.anim.counter() - counter).abs() < 1e-4,
        "counter {} is not the recorded {counter}",
        actor.anim.counter()
    );
    Ok(())
}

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
fn an_end_frame_triggers_retirement_without_clamping_the_counter() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create_with_set(1062, 0, EVENT_SET_WORD));
    words.extend(command(
        0x23,
        0x01 | 0x08,
        &[selector(1062, 0), 0x03, (4u32 << 24) | 2, 2.0f32.to_bits()],
    ));
    for _ in 0..12 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0x00, 0, &[]));
    let mut session = session_with(evd(&words), TestAssets::with_lengths(&[(2, 5.0)]))?;
    for _ in 0..12 {
        session.run()?;
    }
    let counter = session
        .world()
        .actors
        .iter()
        .next()
        .map(|actor| actor.anim.counter())
        .ok_or_else(|| io::Error::other("no actor"))?;
    assert!(
        counter > 2.0,
        "the counter runs past the end frame; it read {counter}"
    );
    Ok(())
}

#[test]
fn root_proxy_delta_is_counter_rotated_by_the_sampled_yaw() {
    let half = std::f32::consts::FRAC_PI_4;
    let rotation = [0.0, -half.sin(), 0.0, half.cos()];
    let yaw = lycoris_engine::animation_driver::root_quaternion_yaw(rotation);
    let step = lycoris_engine::animation_driver::counter_rotate_root_delta([0.0, 3.0, 2.0], yaw);
    assert!((yaw - std::f32::consts::FRAC_PI_2).abs() < 1e-6);
    assert!((step[0] - -2.0).abs() < 1e-6);
    assert!((step[1] - 3.0).abs() < 1e-6);
    assert!(step[2].abs() < 1e-6);
}

#[test]
fn reflect_differ_rotates_local_root_travel_by_the_prior_posture() -> io::Result<()> {
    let mut actors = ActorStore::new();
    let id = match actors.create(1, 0, None, 0)? {
        CreateOutcome::Created(id) => id,
        other => return Err(io::Error::other(format!("unexpected create: {other:?}"))),
    };
    let actor = actors
        .get_mut(id)
        .ok_or_else(|| io::Error::other("actor absent"))?;
    actor.data_attached = true;
    actor.render.differential_motion = true;
    actor.placement.posture.yaw = std::f32::consts::FRAC_PI_2;
    let mut driver = AnimationDriver::new(AnimationLimits::default());
    driver.reflect_differ(&mut actors); // latch this Run's posture
    let actor = actors
        .get_mut(id)
        .ok_or_else(|| io::Error::other("actor absent"))?;
    actor.animation.root_delta = [0.0, 0.0, 2.0];
    actor.animation.root_delta_world_space = false;
    driver.reflect_differ(&mut actors);
    let actor = actors
        .get(id)
        .ok_or_else(|| io::Error::other("actor absent"))?;
    assert!((actor.placement.position.x - 2.0).abs() < 1e-6);
    assert!(actor.placement.position.z.abs() < 1e-6);
    Ok(())
}

#[test]
fn a_natural_motion_chain_publishes_the_outgoing_completion_not_a_cross_clip_span() -> io::Result<()>
{
    let mut words = vec![0, 0];
    words.extend(create_with_set(1141, 0, EVENT_SET_WORD));
    words.extend(animate(1141, 0, 2, 3, 2));
    words.extend(animate(1141, 0, 2, 3, 3));
    for _ in 0..10 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0x00, 0, &[]));
    let mut session = session_with(evd(&words), TestAssets::with_lengths(&[(2, 5.0), (3, 5.0)]))?;
    let mut moving = Vec::new();
    for _ in 0..10 {
        let before_root_step = session
            .world()
            .actors
            .iter()
            .next()
            .map_or([0.0; 3], |actor| actor.local_position().as_array());
        session.run()?;
        if let Some(actor) = session.world().actors.iter().next() {
            let step = applied_root_step(actor, before_root_step);
            if step[2] != 0.0 {
                moving.push(step[2]);
            }
        }
    }
    assert!(
        moving.len() >= 6,
        "chain travel was not published: {moving:?}"
    );
    // Both clips travel +1.0 a frame from a root that restarts at zero. The
    // seam tick publishes the outgoing completion (`end - last sample` = 1.0)
    // plus the re-latched incoming term (zero) — never `0 - 4 = -4`.
    assert_eq!(moving, [1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0]);
    Ok(())
}

/// One session that enters a single blended clip whose root lane is one large
/// constant, and the root deltas it published on every Run.
///
/// `runs` is how many Runs to take; the first is the switch itself.
fn complement_root_deltas(
    lane: [f32; 3],
    velocity: [f32; 3],
    blend: f32,
    length: f32,
    runs: usize,
) -> io::Result<Vec<[f32; 3]>> {
    let mut words = vec![0, 0];
    words.extend(create_with_set(1141, 0, EVENT_SET_WORD));

    words.extend(animate_blended(1141, 0, 2, 3, 2, blend));
    for _ in 0..runs {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0x00, 0, &[]));
    let assets = TestAssets {
        lengths: vec![(2, length)],
        root_lanes: vec![(2, lane)],
        root_velocity: Some(velocity),
        ..TestAssets::default()
    };
    let mut session = session_with(evd(&words), assets)?;
    let mut published = Vec::new();
    for _ in 0..runs {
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
    Ok(published)
}

#[test]
fn a_negative_counter_publishes_no_root_proxy_travel() -> io::Result<()> {
    let published = complement_root_deltas([0.0, 0.0, -140.0], [0.0; 3], 10.0, 20.0, 18)?;
    assert_eq!(
        published.len(),
        18,
        "the actor published on every Run: {published:?}"
    );
    for (run, delta) in published.iter().enumerate() {
        assert_eq!(
            *delta, [0.0; 3],
            "run {run} published {delta:?}; a constant root lane with a zero velocity controller can only publish nothing, because the complement Runs branch past and the clip's own body never differences"
        );
    }
    Ok(())
}

#[test]
fn a_negative_counter_publishes_the_blend_trapezoid_alone() -> io::Result<()> {
    let published = complement_root_deltas([0.0, 0.0, -140.0], [0.0, 0.0, 2.0], 10.0, 20.0, 18)?;

    let ramp: Vec<[f32; 3]> = (0..10)
        .map(|run| {
            let a = 2.0 * (run as f32) / 10.0;
            let b = 2.0 * ((run + 1) as f32) / 10.0;
            [0.0, 0.0, (a + b) * 0.5]
        })
        .collect();
    let expected: Vec<[f32; 3]> = std::iter::repeat_n([0.0; 3], 2)
        .chain(ramp)
        .chain(std::iter::repeat_n([0.0; 3], 6))
        .collect();
    let total: f32 = published.iter().map(|delta| delta[2]).sum();
    assert!(
        (total - 10.0).abs() <= 1.0e-4,
        "the complement's whole travel is T * B / 2 = 10.0, got {total}"
    );
    for (run, (got, want)) in published.iter().zip(expected.iter()).enumerate() {
        for lane in 0..3 {
            assert!(
                (got[lane] - want[lane]).abs() <= 1.0e-5,
                "run {run} lane {lane}: got {got:?}, want {want:?}; only the trapezoid may survive the branch"
            );
        }
    }
    assert_eq!(published.len(), expected.len());
    Ok(())
}

#[test]
fn a_switch_between_distant_root_lanes_publishes_no_cross_clip_span() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create_with_set(1141, 0, EVENT_SET_WORD));
    // Clip 2 is the default `[0, 0, frame]` ramp; clip 3's lane is a constant
    // 500 units away from where clip 2 ends.
    words.extend(animate(1141, 0, 2, 3, 2));
    words.extend(animate(1141, 0, 2, 3, 3));
    for _ in 0..12 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0x00, 0, &[]));
    let assets = TestAssets {
        lengths: vec![(2, 5.0), (3, 5.0)],
        root_lanes: vec![(3, [0.0, 0.0, -500.0])],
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
    let worst = published
        .iter()
        .map(|delta| delta[2].abs())
        .fold(0.0f32, f32::max);
    assert!(
        worst <= 1.0 + 1e-4,
        "a Run published {worst} of Z travel; the outgoing endpoint fold is at \
         most one frame of clip 2 and the 500-unit lane offset is never \
         differenced: {published:?}"
    );
    assert!(
        published.iter().any(|delta| delta[2] > 0.5),
        "the outgoing clip's own travel is still published: {published:?}"
    );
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
fn the_eye_pair_overwrites_only_the_first_two_uv_shift_lanes() -> io::Result<()> {
    let mut pose = ActorPose::default();
    pose.prepare(3)?;
    pose.set_name(0, b"Bip01 Head");
    pose.set_name(1, b"MorphObject");
    pose.set_name(2, b"MorphObject01");

    if let Some(row) = pose.row_mut(1) {
        row.uv_shift = [Some(0.1), Some(0.2), Some(0.3), Some(0.4)];
    }
    let written = pose.write_uv_shift_pair(
        lycoris_engine::head_look::eye::EYE_OBJECT_NAME,
        [-0.5, 0.25],
    );
    assert_eq!(written, 1);
    let row = pose.row(1).ok_or_else(|| io::Error::other("no row"))?;
    assert_eq!(
        row.uv_shift,
        [Some(-0.5), Some(0.25), Some(0.3), Some(0.4)],
        "the eye takes the first pair and the animation keeps the second"
    );
    // A different node of the same tree is untouched, name prefix or not.
    assert_eq!(
        pose.row(2)
            .ok_or_else(|| io::Error::other("no row"))?
            .uv_shift,
        [None; 4]
    );
    assert_eq!(
        pose.row(0)
            .ok_or_else(|| io::Error::other("no row"))?
            .uv_shift,
        [None; 4]
    );
    // An actor whose pose carries no such row publishes nothing, which the
    // session reports rather than inventing a destination.
    let mut bare = ActorPose::default();
    bare.prepare(1)?;
    bare.set_name(0, b"Bip01 Head");
    assert_eq!(
        bare.write_uv_shift_pair(lycoris_engine::head_look::eye::EYE_OBJECT_NAME, [1.0, 1.0]),
        0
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
fn the_attach_data_arm_starts_slot_seven_and_the_sub_wins_the_lanes_it_names() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create_attached(1141, 0, EVENT_SET_WORD));
    words.extend(animate(1141, 0, 0, 3, 2));
    for _ in 0..8 {
        words.extend(command(0x0f, 0, &[]));
    }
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

    assert_eq!(
        actor.animation_slot(7),
        Some((6 << ANIM_KIND_SHIFT) | 1),
        "0x00298368 packs kind 6 with the modelling selector"
    );
    let block = actor
        .animation
        .sub
        .running()
        .ok_or_else(|| io::Error::other("no sub animation armed"))?;
    assert_eq!(block.clip_word(), 0x0700_0001);
    assert_eq!(block.repeats, -1);
    assert_eq!(block.end_frame, 99.0);
    assert_eq!(
        actor.animation.sub_clip.map(|clip| clip.to_string()),
        Some("1652#6.1/2".to_owned())
    );
    // The counter is one step ahead of the frame the pose carries.
    assert_eq!(
        actor.animation.sub.counter(),
        actor.animation.sub_frame + 1.0
    );

    // The overlay: the sub's own row won the lanes it names on the track both
    // clips call `Bip01 Head`, and left the main clip's rotation and
    // visibility on the same row alone.
    let row = actor
        .animation
        .pose
        .row(1)
        .ok_or_else(|| io::Error::other("no row 1"))?;
    let frame = actor.animation.sub_frame;
    assert_eq!(
        row.rgba,
        [
            Some(frame / 100.0),
            Some(1.0),
            Some(0.25),
            Some(frame / 200.0)
        ],
        "rgba modifier+0x40 came from the second controller"
    );
    assert_eq!(row.uv_shift[0], Some(frame / 49.0));
    assert_eq!(
        row.visibility,
        Some(1.0),
        "the main clip's own lane on the same row survives"
    );
    assert!(row.rotation.is_some());
    let main = actor.animation.main_pose.row(1).expect("retained main row");
    assert_eq!(
        main.rgba, [None; 4],
        "sub writes never enter the retained main sample"
    );
    assert_eq!(main.uv_shift, [None; 4]);
    assert_eq!(main.rotation, row.rotation);
    assert_eq!(actor.animation.main_pose.clip(), actor.animation.clip);
    assert_eq!(
        actor.animation.main_pose.frame(),
        actor.animation.pose.frame()
    );
    // Track 0 is the MoveBox proxy and track 2 the per-axis lane; neither is
    // named by the sub clip's channels, so neither moved.
    let root = actor
        .animation
        .pose
        .row(0)
        .ok_or_else(|| io::Error::other("no row 0"))?;
    assert_eq!(root.rgba, [None; 4]);
    let stats = lycoris_engine::session::animation_stats(session.world());
    assert_eq!(stats.sub_arms, 1);
    assert_eq!(stats.sub_stops, 0);
    assert!(stats.sub_poses_sampled > 0);
    assert!(stats.sub_tracks_overlaid > 0);
    Ok(())
}

#[test]
fn general_ez_invalid_active_kind_keeps_the_lasting_row_without_switch() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create_with_set(1141, 0, EVENT_SET_WORD));
    words.extend(command(0x23, 1, &[selector(1141, 0), 0, 30]));
    words.extend(command(0x0f, 0, &[]));
    words.extend(command(0x00, 0, &[]));
    let mut session = session_with(
        evd(&words),
        TestAssets {
            ez_battle: true,
            ..TestAssets::with_lengths(&[(1, 60.0)])
        },
    )?;
    session.advance(3)?;
    let actor = session.world().actors.iter().next().expect("created actor");
    assert_eq!(actor.animation.motion_active_slot, 3);
    assert_eq!(
        actor
            .animation
            .field_lasting
            .as_ref()
            .map(|row| row.resolution.motion),
        Some(1)
    );
    assert_eq!(actor.animation.motion_processor, None);
    assert!(actor.anim.running().is_none());
    assert!(actor.anim.next_parked().is_none());
    Ok(())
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
fn confirmed_complement_cut_stops_strict_before_pose_publication() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create_with_set(1141, 0, EVENT_SET_WORD));
    words.extend(animate(1141, 0, 1, 3, 2));
    for _ in 0..5 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(animate_blended(1141, 0, 1, 3, 4, 10.0));
    for _ in 0..12 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0x00, 0, &[]));
    let payload = evd(&words);
    let assets = || TestAssets {
        confirmed_complement_cut: true,
        ..TestAssets::with_lengths(&[(2, 60.0), (4, 60.0)])
    };
    let mut strict = session_with(payload.clone(), assets())?;
    let error = strict.advance(20).unwrap_err();
    let fault = error
        .get_ref()
        .and_then(|value| value.downcast_ref::<lycoris_engine::accuracy::UnsupportedBehavior>())
        .expect("typed AM10 stop");
    assert_eq!(fault.finding, "AM10");
    assert!(fault.form.contains("complement channel"));
    let mut options = common::session_options();
    options.policy = PlaybackPolicy {
        hero_loaded_at_entry: false,
        accuracy: lycoris_engine::accuracy::AccuracyPolicy::Preview,
        ..PlaybackPolicy::default()
    };
    let mut preview = PlaybackSession::start(prepared(payload), Box::new(assets()), options)?;
    preview.advance(20)?;
    Ok(())
}

#[test]
fn partial_sub_colour_overlay_writes_persistent_renderer_before_publication() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create_attached(1141, 0, EVENT_SET_WORD));
    words.extend(animate(1141, 0, 0, 3, 2));
    for _ in 0..6 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0x00, 0, &[]));
    let payload = evd(&words);
    let mut strict = session_with(
        payload.clone(),
        TestAssets {
            sub_colour_rate: true,
            ..TestAssets::with_lengths(&[(1, 99.0), (2, 99.0)])
        },
    )?;
    strict.advance(6)?;
    let actor = strict
        .world()
        .actors
        .iter()
        .next()
        .ok_or_else(|| io::Error::other("missing colour actor"))?;
    let owner = actor
        .animation
        .colours
        .as_ref()
        .ok_or_else(|| io::Error::other("missing colour owner"))?;
    assert_eq!(owner.colour_value_for_node(0), Ok([0.2, 0.3, 0.4, 0.5]));
    let latest = strict
        .history()
        .newest_tick()
        .ok_or_else(|| io::Error::other("missing colour publication"))?;
    let published = strict
        .history()
        .peek(latest)
        .ok_or_else(|| io::Error::other("missing colour snapshot"))?;
    assert_eq!(
        published.poses[0].object_colours.as_ref().unwrap()[0].value,
        [0.2, 0.3, 0.4, 0.5]
    );
    assert!(owner.values.renderers()[0].written);
    let mut options = common::session_options();
    options.policy = PlaybackPolicy {
        hero_loaded_at_entry: false,
        accuracy: lycoris_engine::accuracy::AccuracyPolicy::Preview,
        ..PlaybackPolicy::default()
    };
    let mut preview = PlaybackSession::start(
        prepared(payload),
        Box::new(TestAssets {
            sub_colour_rate: true,
            ..TestAssets::with_lengths(&[(1, 99.0), (2, 99.0)])
        }),
        options,
    )?;
    preview.advance(6)?;
    Ok(())
}

#[test]
fn an_attach_sub_animation_publishes_without_a_main_clip() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(create_attached(1141, 0, EVENT_SET_WORD));
    for _ in 0..6 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0x00, 0, &[]));
    let mut session = session_with(evd(&words), TestAssets::with_lengths(&[(1, 99.0)]))?;
    session.advance(6)?;

    let actor = session
        .world()
        .actors
        .iter()
        .next()
        .ok_or_else(|| io::Error::other("no actor"))?;
    assert!(
        actor.anim.running().is_none(),
        "no primary SAF was requested"
    );
    assert!(
        actor.animation.main_pose.clip().is_none(),
        "sub-only publication cannot masquerade as a main sample"
    );
    let frame = actor.animation.sub_frame;
    let head = (0..actor.animation.pose.len())
        .find(|track| actor.animation.pose.name(*track) == Some(b"Bip01 Head"))
        .and_then(|track| actor.animation.pose.row(track))
        .ok_or_else(|| io::Error::other("sub-only head row was not retained"))?;
    assert_eq!(head.uv_shift[0], Some(frame / 49.0));
    assert_eq!(
        actor.animation.pose.clip(),
        actor.animation.sub_clip,
        "the sub sample supplies publication metadata when no main clip runs"
    );

    let latest = session
        .history()
        .newest_tick()
        .ok_or_else(|| io::Error::other("nothing published"))?;
    let snapshot = session
        .history()
        .peek(latest)
        .ok_or_else(|| io::Error::other("tick not retained"))?;
    let published = snapshot
        .poses
        .first()
        .ok_or_else(|| io::Error::other("sub-only pose was not published"))?;
    let row = published
        .tracks
        .iter()
        .find(|track| track.name() == b"Bip01 Head")
        .ok_or_else(|| io::Error::other("sub-only row absent from presentation"))?;
    assert_eq!(row.pose.uv_shift[0], Some(frame / 49.0));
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
fn the_overlay_takes_named_lanes_by_occurrence_and_refuses_the_root_proxy() -> io::Result<()> {
    let mut main = ActorPose::default();
    main.prepare(3)?;
    main.set_name(0, b"root");
    main.set_name(1, b"lelf02_body");
    main.set_name(2, b"lelf02_body");
    for track in 0..3 {
        if let Some(row) = main.row_mut(track) {
            row.position = Some([1.0, 2.0, 3.0]);
            row.visibility = Some(1.0);
            row.rgba[0] = Some(9.0);
        }
    }
    let mut sub = ActorPose::default();
    sub.prepare(3)?;
    sub.set_name(0, b"root");
    sub.set_name(1, b"lelf02_body");
    sub.set_name(2, b"lelf02_body");
    if let Some(row) = sub.row_mut(0) {
        // A whole position on the proxy row: refused, not folded.
        row.position = Some([7.0, 7.0, 7.0]);
    }
    if let Some(row) = sub.row_mut(1) {
        row.rgba = [
            Some(0.199_050_13),
            Some(1.309_936_5),
            Some(0.534_986_6),
            Some(0.895_656_6),
        ];
        row.uv_shift[0] = Some(11.0 / 49.0);
    }
    // The second occurrence of the same name goes to the second matching row.
    if let Some(row) = sub.row_mut(2) {
        row.scale = Some([2.0, 2.0, 2.0]);
    }
    sub.push_morph_write(TrackMorphWrite {
        track: 2,
        channel: 5,
        target_id: 7,
        weight: 42.5,
    })?;
    let outcome = main.overlay(&sub, (Some(0), None))?;
    assert_eq!(outcome.driven_tracks, 3);
    assert_eq!(outcome.tracks, 3);
    assert_eq!(
        outcome.root_tracks, 1,
        "the proxy row's position is refused"
    );
    assert_eq!(outcome.unbound_tracks, 0);
    assert_eq!(
        main.row(0).and_then(|row| row.position),
        Some([1.0, 2.0, 3.0]),
        "the MoveBox row kept the main clip's own sample"
    );
    let wing = main.row(1).ok_or_else(|| io::Error::other("no row 1"))?;
    assert_eq!(
        wing.rgba,
        [
            Some(0.199_050_13),
            Some(1.309_936_5),
            Some(0.534_986_6),
            Some(0.895_656_6)
        ],
        "757_02 - Effect, Elf Wing.p2s's own rgba modifier+0x40"
    );
    assert_eq!(wing.uv_shift[0], Some(11.0 / 49.0));
    assert_eq!(
        wing.visibility,
        Some(1.0),
        "a lane the sub does not name is the main clip's"
    );
    assert_eq!(
        main.row(2).and_then(|row| row.scale),
        Some([2.0, 2.0, 2.0]),
        "the second occurrence of the name reached the second row"
    );
    assert_eq!(
        main.row(2).map(|row| row.rgba[0]),
        Some(Some(9.0)),
        "and left that row's other lanes alone"
    );
    assert_eq!(
        main.morph_writes(),
        &[TrackMorphWrite {
            track: 2,
            channel: 5,
            target_id: 7,
            weight: 42.5,
        }],
        "the morph sidecar follows the same duplicate-name occurrence binding"
    );

    // A name the main clip does not carry still binds against the shared model
    // handler and therefore needs its own publication row.
    let mut orphan = ActorPose::default();
    orphan.prepare(1)?;
    orphan.set_name(0, b"nothing");
    if let Some(row) = orphan.row_mut(0) {
        row.rgba[3] = Some(0.5);
    }
    orphan.push_morph_write(TrackMorphWrite {
        track: 0,
        channel: 0,
        target_id: 3,
        weight: 75.0,
    })?;
    let outcome = main.overlay(&orphan, (None, None))?;
    assert_eq!(outcome.unbound_tracks, 0);
    assert_eq!(outcome.tracks, 1);
    assert_eq!(main.name(3), Some(b"nothing".as_slice()));
    assert_eq!(main.row(3).map(|row| row.rgba[3]), Some(Some(0.5)));
    assert_eq!(main.morph_writes()[1].track, 3);
    Ok(())
}

#[test]
fn an_arrived_route_takes_the_running_clips_position_differ() -> io::Result<()> {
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
    actor.render.differential_motion = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(0, EVENT_SET_WORD);
    // Establish ownership for the manually seeded live clip.
    actor.animation.direct_motion_count = 1;
    actor.animation.motion_status = 2;
    let mut driver = AnimationDriver::new(AnimationLimits::default());
    // Behaviour 3: replace | position differ, the word a walk carries.
    assert!(driver.park(
        &mut actors,
        id,
        AnimationRequest {
            index: 3,
            slot: 0,
            behaviour: behaviour::REPLACE | behaviour::POSITION_DIFFER,
            end_frame: 100.0,
            ..AnimationRequest::default()
        }
    ));
    let mut assets = TestAssets::with_lengths(&[(3, 100.0)]);
    let mut walked = 0.0f32;
    for _ in 0..4 {
        let before_root_step = actors.get(id).unwrap().local_position().as_array();
        driver.run(&mut actors, &mut assets, 1.0)?;
        walked += actors
            .get(id)
            .map_or(0.0, |actor| applied_root_step(actor, before_root_step)[2]);
    }
    assert!(
        walked > 1.0,
        "the travelling MoveBox published {walked} units while the route ran"
    );

    // The arrival Run's edit.
    driver.move_end_differ_bits(&mut actors, id);
    let behaviour = actors
        .get(id)
        .and_then(|actor| actor.anim.running())
        .map(|block| block.behaviour)
        .ok_or_else(|| io::Error::other("no running block"))?;
    assert_eq!(
        behaviour & behaviour::POSITION_DIFFER,
        0,
        "0x002B1050/0x002B1058: the running block lost bit 1"
    );
    assert_eq!(
        behaviour & behaviour::ROTATION_DIFFER,
        behaviour::ROTATION_DIFFER,
        "0x002B1060/0x002B1068: and gained bit 2"
    );

    let mut after = 0.0f32;
    for _ in 0..12 {
        let before_root_step = actors.get(id).unwrap().local_position().as_array();
        driver.run(&mut actors, &mut assets, 1.0)?;
        after += actors
            .get(id)
            .map_or(0.0, |actor| applied_root_step(actor, before_root_step)[2]);
    }
    assert!(
        actors
            .get(id)
            .and_then(|actor| actor.anim.running())
            .is_some(),
        "the clip is still playing; only its differ bit was taken"
    );
    assert_eq!(
        after, 0.0,
        "0x002A4500 has no gate left, so twelve deferred Runs publish nothing"
    );
    assert_eq!(driver.stats().move_end_differ_edits, 1);
    Ok(())
}

#[test]
fn a_paused_route_takes_the_stop_idle_on_the_pause_run() -> io::Result<()> {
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
    actor.render.differential_motion = true;
    actor.anim.set_data_attached();
    actor.set_animation_slot(0, FIELD_SET_WORD & 0xffff);

    let mut assets = TestAssets::with_lengths(&[(1, 100.0), (3, 30.0), (4, 30.0)]);
    let mut driver = AnimationDriver::new(AnimationLimits::default());
    assert!(driver.park(
        &mut actors,
        id,
        AnimationRequest {
            index: 3,
            slot: 0,
            behaviour: behaviour::REPLACE | behaviour::POSITION_DIFFER,
            end_frame: 30.0,
            ..AnimationRequest::default()
        }
    ));

    if let Some(actor) = actors.get_mut(id) {
        actor.animation.field_lasting = Some(FieldLasting {
            resolution: EzResolution {
                processor: EzProcessor::Field,
                motion: 2,
                group: 0,
                index: 3,
                set: FIELD_SET_WORD & 0xffff,
                slot: 0,
            },
            request: lycoris_engine::complement::EzRequest {
                request: 3,
                flags: 0x46,
                pending_blend: None,
                play_speed: 1.0,
            },
            pending_blend: None,
        });
    }
    let mut walked = 0.0f32;
    for _ in 0..4 {
        let before_root_step = actors.get(id).unwrap().local_position().as_array();
        driver.run(&mut actors, &mut assets, 1.0)?;
        walked += actors
            .get(id)
            .map_or(0.0, |actor| applied_root_step(actor, before_root_step)[2]);
    }
    assert!(
        walked > 1.0,
        "the walk published {walked} units while the route ran"
    );

    // The pause Run.
    assert!(
        driver.field_move_pause(&mut actors, &mut assets, id, 4)?,
        "0x002B23B4: the pause's switch is parked"
    );
    driver.run(&mut actors, &mut assets, 1.0)?;
    let block = actors
        .get(id)
        .and_then(|actor| actor.anim.running())
        .ok_or_else(|| io::Error::other("no running block"))?;
    assert_eq!(
        block.index, 1,
        "the authored stop/idle, motion 1 of group 0"
    );
    assert_eq!(
        block.behaviour,
        behaviour::REPLACE | behaviour::ROTATION_DIFFER,
        "0x002B23B8's literal 4 plus REPLACE is the console's 0x05"
    );
    assert_eq!(
        block.behaviour & behaviour::POSITION_DIFFER,
        0,
        "0x002A4500: with bit 1 clear the block publishes no translation"
    );
    assert_eq!(block.repeats, -1, "SetAnimationToMotionSwitch 0x002D9BEC");
    assert_eq!(
        actors.get(id).map(|actor| actor.anim.blend()),
        Some(10.0),
        "the presence arm's own ten-frame blend"
    );

    let mut after = 0.0f32;
    for _ in 0..40 {
        let before_root_step = actors.get(id).unwrap().local_position().as_array();
        driver.run(&mut actors, &mut assets, 1.0)?;
        after += actors
            .get(id)
            .map_or(0.0, |actor| applied_root_step(actor, before_root_step)[2]);
    }
    assert_eq!(
        after, 0.0,
        "the paused character publishes exactly zero over the next forty Runs"
    );
    Ok(())
}

#[test]
fn p09_colour_overlay_preserves_disjoint_lanes_and_duplicate_names() -> io::Result<()> {
    let mut main = ActorPose::default();
    let mut sub = ActorPose::default();
    main.prepare(2)?;
    sub.prepare(2)?;
    for i in 0..2 {
        main.set_name(i, b"shared");
        sub.set_name(i, b"shared");
    }
    *main.row_mut(0).unwrap() = TrackPose {
        colour_rate: [0.2, 0.3, 0.4, 0.9],
        colour_rate_written: true,
        colour_rate_lanes: 0b0111,
        ..TrackPose::default()
    };
    *main.row_mut(1).unwrap() = TrackPose {
        colour_rate: [0.6, 0.7, 0.8, 0.25],
        colour_rate_written: true,
        colour_rate_lanes: 0b1000,
        ..TrackPose::default()
    };
    *sub.row_mut(0).unwrap() = TrackPose {
        colour_rate: [99.0, 99.0, 99.0, 0.5],
        colour_rate_written: true,
        colour_rate_lanes: 0b1000,
        ..TrackPose::default()
    };
    *sub.row_mut(1).unwrap() = TrackPose {
        colour_rate: [0.1, 0.15, 0.2, 99.0],
        colour_rate_written: true,
        colour_rate_lanes: 0b0111,
        ..TrackPose::default()
    };
    let outcome = main.overlay(&sub, (None, None))?;
    assert_eq!(main.row(0).unwrap().colour_rate, [0.2, 0.3, 0.4, 0.5]);
    assert_eq!(main.row(1).unwrap().colour_rate, [0.1, 0.15, 0.2, 0.25]);
    assert_eq!(main.row(0).unwrap().colour_rate_lanes, 15);
    assert_eq!(main.row(1).unwrap().colour_rate_lanes, 15);
    assert_eq!(outcome.colour_rate_quads, 2);
    // The later writer can change alpha again without replaying stale RGB.
    sub.row_mut(0).unwrap().colour_rate[3] = 0.75;
    main.overlay(&sub, (None, None))?;
    assert_eq!(main.row(0).unwrap().colour_rate, [0.2, 0.3, 0.4, 0.75]);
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

#[test]
fn forced_replacement_publishes_current_outgoing_travel_with_its_own_gate() -> io::Result<()> {
    for outgoing_behaviour in [0, 2] {
        let mut words = vec![0, 0];
        words.extend(create_with_set(1141, 0, EVENT_SET_WORD));
        words.extend(animate(1141, 0, outgoing_behaviour, 3, 2));
        words.extend(command(0x0f, 0, &[]));
        words.extend(command(0x0f, 0, &[]));
        // Incoming translation differ is off: only the outgoing gate can
        // publish this Run's root travel. Neither clip is near its end.
        words.extend(animate(1141, 0, 1, 3, 3));
        for _ in 0..8 {
            words.extend(command(0x0f, 0, &[]));
        }
        let mut session = session_with(
            evd(&words),
            TestAssets::with_lengths(&[(2, 100.0), (3, 100.0)]),
        )?;
        let mut prior = None;
        let mut observed = false;
        for _ in 0..12 {
            let before_root_step = session
                .world()
                .actors
                .iter()
                .next()
                .map_or([0.0; 3], |actor| actor.local_position().as_array());
            session.run()?;
            if let Some(actor) = session.world().actors.iter().next() {
                if let Some(request) = actor.anim.running() {
                    if request.index == 3 && prior.is_some() && !observed {
                        assert!(prior.unwrap() < 99.0);
                        assert_eq!(
                            applied_root_step(actor, before_root_step),
                            [0.0, 0.0, if outgoing_behaviour == 2 { 1.0 } else { 0.0 }]
                        );
                        observed = true;
                    }
                    if request.index == 2 {
                        prior = Some(actor.anim.counter());
                    }
                }
            }
        }
        assert!(observed, "forced replacement must execute");
    }
    Ok(())
}
