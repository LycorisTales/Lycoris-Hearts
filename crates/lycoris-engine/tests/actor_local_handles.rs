use crate::common::{self, command, selector};
use lycoris_core::{DiskIndex, GameBuild};
use lycoris_engine::{
    animation_driver::{ActorPose, ClipAddress, PoseOutcome, PoseRequest, ResolvedClip},
    commands::actor_semantics::{AbstractionEntry, BackgroundView, WorldView},
    defaults::ScriptDefaults,
    event_values::ScriptValues,
    world::{EventAssets, PackageFacts, PlaybackPolicy},
};
use std::io;

#[test]
fn actor_view_uses_callers_local_handles_defaults_and_variant_bytes() {
    let defaults = ScriptDefaults {
        status: 0,
        character: 12,
        variant: 4,
        object_name: [0; 16],
    };
    let mut values = ScriptValues {
        local: [0; 10],
        mode: 1,
    };
    values.local[0] = 0x00_07_0fa9; // ordinary effect 4009, variant 7
    values.local[9] = 0x12_03_04e2;
    let rows = [
        AbstractionEntry {
            code: 9902,
            number: 12,
            variant: 0,
        },
        AbstractionEntry {
            code: 9952,
            number: 2002,
            variant: 3,
        },
        AbstractionEntry {
            code: 9970,
            number: 1002,
            variant: 5,
        },
    ];
    let view = WorldView {
        actors: &[],
        background: BackgroundView {
            kind: 0x2000,
            scene: false,
        },
        abstraction: &rows,
        script_characters: Some((&defaults, &values)),
        current_character: 3,
        armour_type: None,
        person_action_present: false,
    };
    assert_eq!(view.resolve(0, 99).unwrap(), (12, 4));
    assert_eq!(view.resolve(9953, 99).unwrap(), (4009, 7));
    assert_eq!(view.resolve(9962, 99).unwrap(), (1250, 3));
    assert_eq!(view.resolve(9900, 2).unwrap(), (3, 2));
    assert_eq!(view.resolve(9902, 6).unwrap(), (12, 6));
    assert_eq!(view.resolve(9952, 0).unwrap(), (2002, 3));
    assert_eq!(view.resolve(9970, 0).unwrap(), (1002, 5));
    assert_eq!(view.resolve(4009, 200).unwrap(), (4009, 0x12));
    assert_eq!(view.resolve(4009, 201).unwrap(), (4009, 3));
    assert_eq!(view.resolve(4009, 239).unwrap(), (4009, 0xa9));
    let second = ScriptValues {
        local: [selector(4017, 2); 10],
        mode: 1,
    };
    let second_view = WorldView {
        script_characters: Some((&defaults, &second)),
        ..view
    };
    assert_eq!(second_view.resolve(9953, 0).unwrap(), (4017, 2));
    assert_eq!(
        view.resolve(9953, 0).unwrap(),
        (4009, 7),
        "contexts must never share locals"
    );
}

struct PopAssets;
impl EventAssets for PopAssets {
    common::animation::controller_fixture!();
    fn package_facts(&mut self, _: DiskIndex) -> io::Result<Option<PackageFacts>> {
        Ok(Some(PackageFacts {
            present: true,
            ..PackageFacts::default()
        }))
    }
    fn clip_facts_at(
        &mut self,
        _: ClipAddress,
        _: f32,
        had_controller: bool,
    ) -> io::Result<Option<ResolvedClip>> {
        Ok(Some(common::animation::resolved_clip(
            8.0,
            [0.0; 3],
            had_controller,
        )))
    }
    fn sample_pose(
        &mut self,
        request: PoseRequest<'_>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        common::animation::prepare_pose(pose)?;
        Ok(Some(common::animation::finish_pose(
            pose,
            request.frame,
            false,
        )))
    }
}

#[test]
fn a_created_local_handle_attaches_positions_and_waits_for_its_actual_finite_clip() -> io::Result<()>
{
    local_pop(false)
}

#[test]
fn a_local_position_source_refreshes_its_attached_parent_chain_in_the_same_run() -> io::Result<()> {
    local_pop(true)
}

fn local_pop(attached_source: bool) -> io::Result<()> {
    let mut words = vec![0, 0];
    let source = selector(7, 2);
    words.extend(common::animation::create_with_set(7, 2, 0x1401));
    words.extend(command(0x22, 1, &[source]));
    words.extend(command(
        0x30,
        0x81,
        &[
            source,
            0,
            100.0f32.to_bits(),
            200.0f32.to_bits(),
            300.0f32.to_bits(),
        ],
    ));
    // Operation 15 takes this character's posture and applies authored yaw.
    words.extend(command(
        0x2d,
        1,
        &[source, 0x0001_008f, std::f32::consts::FRAC_PI_2.to_bits()],
    ));
    // Command14 source kind15 is immediate; kind0 reads config flags.
    words.extend(command(0x14, 0, &[0x0f10, 1001, source]));
    // A pre-existing sibling prevents an actor-number-only implementation
    // from passing: the returned local handle must choose the fresh variant.
    words.extend(common::animation::create_with_set(4009, 9, 0x1401));
    words.extend(command(0x20, 0x41, &[4009, 0x21, 0x0001_0101, 0x1401]));
    words.extend(command(0x14, 0, &[0x110, 1000, 17]));
    words.extend(command(0x22, 1, &[9953]));
    if attached_source {
        words.extend(common::animation::create_with_set(8, 0, 0x1401));
        words.extend(command(0x22, 1, &[8]));
        words.extend(command(
            0x30,
            0x81,
            &[
                8,
                0,
                1000.0f32.to_bits(),
                20.0f32.to_bits(),
                (-500.0f32).to_bits(),
            ],
        ));
        // Attach and rewrite the source local in one script Run, then read
        // its root before the ordinary attached-placement stage can fold it.
        let mut attach = command(0x26, 3, &[source, 8]);
        attach[0] |= 1 << 31;
        words.extend(attach);
        let mut local = command(
            0x30,
            0x81,
            &[
                source,
                0,
                10.0f32.to_bits(),
                5.0f32.to_bits(),
                20.0f32.to_bits(),
            ],
        );
        local[0] |= 1 << 31;
        words.extend(local);
    }
    words.extend(command(
        0x30,
        0x31,
        &[
            9953,
            0,
            9954,
            0.0f32.to_bits(),
            (-80.0f32).to_bits(),
            50.0f32.to_bits(),
        ],
    ));
    words.extend(common::animation::animate(9953, 0, 1, 3, 4));
    words.extend(command(0x03, 0, &[0x0001_0006, 9953]));
    words.extend(command(0x10, 0, &[0x0001_004d]));
    words.extend(command(0x00, 0, &[]));
    let mut session = common::session_with(
        common::evd(&words),
        PopAssets,
        GameBuild::Usa,
        PlaybackPolicy {
            hero_loaded_at_entry: false,
            ..PlaybackPolicy::default()
        },
    )?;
    let mut started = None;
    let mut finished = None;
    let mut released = None;
    let mut counters = Vec::new();
    let mut posed = false;
    for _ in 0..40 {
        session.run()?;
        let tick = session.tick().0;
        if let Some(effect) = session
            .world()
            .actors
            .iter()
            .find(|actor| actor.number == 4009 && actor.packed & 0xff == 0)
        {
            // The native finish tail retires controllers after publication;
            // the aggregate terminal pose remains visible to the effect.
            if let Some(running) = effect.anim.running() {
                started.get_or_insert(tick);
                assert!(effect.data_attached);
                assert_eq!((running.slot, running.index, running.repeats), (3, 4, 0));
                assert_eq!(effect.anim.end_frame(), Some(8.0));
                let clip = effect
                    .animation
                    .clip
                    .expect("the finite request must resolve an actual clip");
                assert_eq!((clip.set, clip.index, clip.slot), (0x1401, 4, 3));
                let actual = effect.placement.position.as_array();
                let expected = if attached_source {
                    [1060.0, -55.0, -480.0]
                } else {
                    [150.0, 120.0, 300.0]
                };
                for (got, expected) in actual.into_iter().zip(expected) {
                    assert!(
                        (got - expected).abs() < 0.001,
                        "rotated local offset: {actual:?}"
                    );
                }
                counters.push(effect.anim.counter());
                posed |= effect
                    .animation
                    .pose
                    .row(2)
                    .and_then(|row| row.position_axis[1])
                    .is_some_and(|value| value > 0.0);
                assert!(
                    !session.interpreter().flags.get(77),
                    "type-6 must hold while the finite clip runs"
                );
            } else if started.is_some() {
                assert!(effect.animation.clip.is_none());

                assert!(effect.animation.sub_clip.is_some());
                assert_eq!(
                    effect
                        .animation
                        .pose
                        .row(2)
                        .and_then(|row| row.position_axis[1]),
                    Some(effect.animation.sub_frame * 2.0),
                    "the independent secondary controller continues publishing"
                );
                if finished.is_none() {
                    assert_eq!(
                        effect.animation.pose.frame(),
                        8.0,
                        "the terminal main pass reaches the authored endpoint"
                    );
                    assert_eq!(effect.anim.counter(), 0.0, "Stop resets the clock");
                }
                finished.get_or_insert(tick);
            }
        }
        if session.interpreter().flags.get(77) {
            released.get_or_insert(tick);
        }
    }
    let started = started.expect("local handle must select and animate the effect");
    let finished = finished.expect("authored finite clip must complete");
    let released = released.expect("type-6 must release after completion");
    assert!(
        finished - started >= 8,
        "the full authored interval must play: {started}..{finished}"
    );
    assert!(
        released > finished,
        "script continuation follows the animation stage: {finished} -> {released}"
    );
    eprintln!(
        "LOCAL_POP_ACCEPT attached={attached_source} start={started} finish={finished} continuation={released} active_samples={}",
        counters.len()
    );
    assert!(counters.windows(2).any(|pair| pair[1] > pair[0]));
    assert!(
        posed,
        "the live actor must publish sampled animation channels"
    );
    let sibling = session
        .world()
        .actors
        .iter()
        .find(|actor| actor.number == 4009 && actor.packed & 0xff == 9)
        .unwrap();
    assert!(!sibling.data_attached && sibling.anim.running().is_none());
    Ok(())
}
