//! Native logical field requests must select their transition-table clips.
use crate::common;
use lycoris_core::{DiskIndex, GameBuild};
use lycoris_engine::{
    actors::{ActorId, CreateOutcome},
    animation_driver::{
        ActorPose, ClipAddress, EzProcessor, EzResolution, PoseOutcome, PoseRequest, ResolvedClip,
    },
    complement::{AnimationRequest, behaviour},
    flags::EventFlags,
    interpreter::Interpreter,
    rng::EngineRandom,
    session::PlaybackSession,
    world::{EventAssets, PackageFacts, PlaybackPolicy, World},
};
use std::io;

struct MotionAssets;
impl EventAssets for MotionAssets {
    common::animation::controller_fixture!();
    fn package_facts(&mut self, _: DiskIndex) -> io::Result<Option<PackageFacts>> {
        Ok(Some(PackageFacts {
            present: true,
            ..PackageFacts::default()
        }))
    }
    fn ez_motion(
        &mut self,
        _: DiskIndex,
        request: u8,
        _: u8,
        slots: &[Option<u32>],
    ) -> io::Result<Option<EzResolution>> {
        let Some((motion, group)) = lycoris_assets::motion::EZ_MOTION_FIELD
            .get(usize::from(request))
            .copied()
        else {
            return Ok(None);
        };
        let Some(set) = slots.first().copied().flatten() else {
            return Ok(None);
        };
        Ok(Some(EzResolution {
            processor: EzProcessor::Field,
            motion,
            group,
            index: u32::from(group) * 30 + u32::from(motion),
            set,
            slot: 0,
        }))
    }
    fn field_motion_presence(&mut self, _: DiskIndex, _: u32, _: u8) -> io::Result<Option<u8>> {
        Ok(Some(1)) // Both walk halves; no start or stop clips.
    }
    fn clip_facts_at(
        &mut self,
        _: ClipAddress,
        _: f32,
        had_controller: bool,
    ) -> io::Result<Option<ResolvedClip>> {
        Ok(Some(common::animation::resolved_clip(
            12.0,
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
            request.blend != 0.0,
        )))
    }
}

fn session(request: u32, flags: u32) -> io::Result<PlaybackSession> {
    let mut words = vec![0, 0];
    let mut create = common::animation::create_with_set(20, 0, (1 << 10) | 1);
    create[0] |= 1 << 31;
    words.extend(create);
    words.extend(common::command(0x22, 1, &[20]));
    words.extend(common::command(
        0x23,
        1,
        &[common::selector(20, 0), flags, request],
    ));
    for _ in 0..160 {
        words.extend(common::command(0x0f, 0, &[]));
    }
    common::session_with(
        common::evd(&words),
        MotionAssets,
        GameBuild::Usa,
        PlaybackPolicy {
            hero_loaded_at_entry: false,
            ..PlaybackPolicy::default()
        },
    )
}

#[test]
fn talk_ez8_uses_logical_column6_and_loops_physical_pose10() -> io::Result<()> {
    let mut session = session(8, 4)?;
    session.advance(30)?;
    let actor = session
        .world()
        .actors
        .iter()
        .find(|actor| actor.number == 20)
        .unwrap();
    let lasting = actor
        .animation
        .field_lasting
        .expect("talk must retain the field request");
    assert_eq!(lasting.resolution.motion, 6);
    let running = actor.anim.running().unwrap();
    assert_eq!(
        running.index, 10,
        "USA 0034FCA0+15 maps logical request6 to physical pose10"
    );
    assert_eq!(running.repeats, -1);
    assert_eq!(running.behaviour & behaviour::POSITION_DIFFER, 0);
    let switches = actor.animation.switches;
    session.advance(40)?;
    let actor = session
        .world()
        .actors
        .iter()
        .find(|actor| actor.number == 20)
        .unwrap();
    assert_eq!(actor.anim.running().unwrap().index, 10);
    assert_eq!(
        actor.animation.switches, switches,
        "lasting talk must not restart each Run"
    );
    Ok(())
}

#[test]
fn reaction_actions_use_physical_kick8_hit9_then_rewrite_lasting_idle() -> io::Result<()> {
    for (ez, logical, physical) in [(6, 4, 8), (7, 5, 9)] {
        let mut session = session(ez, 5)?;
        session.advance(4)?;
        let actor = session
            .world()
            .actors
            .iter()
            .find(|actor| actor.number == 20)
            .unwrap();
        assert_eq!(
            actor.animation.field_lasting.unwrap().resolution.motion,
            logical
        );
        assert_eq!(actor.anim.running().unwrap().index, physical);
        assert_eq!(actor.anim.running().unwrap().repeats, 0);
        session.advance(40)?;
        let actor = session
            .world()
            .actors
            .iter()
            .find(|actor| actor.number == 20)
            .unwrap();
        assert_eq!(actor.anim.running().unwrap().index, 1);
        assert_eq!(
            actor.animation.field_lasting.unwrap().resolution.motion,
            1,
            "USA 002BCF08..34 rewrites the lasting request from table byte6"
        );
        let switches = actor.animation.switches;
        session.advance(30)?;
        assert_eq!(
            session
                .world()
                .actors
                .iter()
                .find(|actor| actor.number == 20)
                .unwrap()
                .animation
                .switches,
            switches,
            "the completed reaction must not retrigger"
        );
    }
    Ok(())
}

fn paused_person() -> io::Result<(World, ActorId)> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let file = lycoris_engine::placement::character_file(20, GameBuild::Usa).unwrap();
    let id = match world.actors.create(20, 0, Some(file), 0)? {
        CreateOutcome::Created(id) => id,
        other => return Err(io::Error::other(format!("unexpected create {other:?}"))),
    };
    world.actors.get_mut(id).unwrap().data_attached = true;
    world.actors.get_mut(id).unwrap().anim.set_data_attached();
    world
        .actors
        .get_mut(id)
        .unwrap()
        .set_animation_slot(0, (1 << 10) | 1);
    assert!(world.animation.park(
        &mut world.actors,
        id,
        AnimationRequest {
            index: 10,
            slot: 0,
            repeats: -1,
            behaviour: behaviour::REPLACE,
            ..AnimationRequest::default()
        }
    ));
    world
        .animation
        .run(&mut world.actors, &mut MotionAssets, 1.0)?;
    let person = world.persons.get_mut(20).unwrap();
    person.list = 1;
    person.phase = 37;
    person.reaction_motion = 3;
    Ok((world, id))
}

#[test]
fn person_recovery_forces_ten_frame_blend_then_finite_walk_halves() -> io::Result<()> {
    let (mut world, id) = paused_person()?;
    let mut interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    lycoris_engine::person::run(&mut world, &mut MotionAssets, &mut interpreter)?;
    let pending = world
        .actors
        .get(id)
        .unwrap()
        .animation
        .field_lasting
        .unwrap();
    assert_eq!(
        (
            pending.resolution.motion,
            pending.request.flags,
            pending.pending_blend
        ),
        (2, 7, Some(10.0))
    );
    world
        .animation
        .run(&mut world.actors, &mut MotionAssets, 1.0)?;
    let actor = world.actors.get(id).unwrap();
    assert_eq!(actor.anim.running().unwrap().index, 3);
    assert_eq!(actor.anim.running().unwrap().repeats, 0);
    assert_eq!(
        actor.anim.blend(),
        10.0,
        "ActRun USA 0038BF34..38 explicitly sets pending blend10"
    );
    let saved = world.actors.clone();
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..55 {
        world
            .animation
            .run(&mut world.actors, &mut MotionAssets, 1.0)?;
        let running = world.actors.get(id).unwrap().anim.running().unwrap();
        seen.insert(running.index);
        assert_eq!(running.repeats, 0);
    }
    assert_eq!(seen, std::collections::BTreeSet::from([3, 4]));
    let final_state = world.actors.get(id).unwrap().animation.clone();
    world.actors = saved;
    for _ in 0..55 {
        world
            .animation
            .run(&mut world.actors, &mut MotionAssets, 1.0)?;
    }
    assert_eq!(world.actors.get(id).unwrap().animation, final_state);
    Ok(())
}

#[test]
fn a_flying_reaction_returns_to_flight_idle_without_reentering_flight() {
    for now in [8, 9] {
        let next =
            lycoris_engine::complement::field_locomotion_plan(now, 5, 1, 5, 0, 1, 1, true).unwrap();
        assert_eq!(
            (next.row.start_motion, next.group),
            (1, 5),
            "USA 002BCF70..84 preserves the current flight group"
        );
    }
}
