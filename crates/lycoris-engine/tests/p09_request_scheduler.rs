use crate::common::{command, evd, prepared_usa, selector};
use lycoris_core::DiskIndex;
use lycoris_engine::{
    animation_driver::{
        ActorPose, ClipAddress, EzProcessor, EzResolution, PoseOutcome, PoseRequest, ResolvedClip,
    },
    session::PlaybackSession,
    world::{EventAssets, PlaybackPolicy},
};
use std::io;

const BATTLE_SET: u32 = 0x0001_0000 | (3 << 10) | 1;

struct BattleAssets;
impl EventAssets for BattleAssets {
    fn package_facts(
        &mut self,
        _: DiskIndex,
    ) -> io::Result<Option<lycoris_engine::world::PackageFacts>> {
        Ok(Some(crate::common::no_optional_actor_facts()))
    }

    fn actor_colour_layout(
        &mut self,
        _: DiskIndex,
        _: Option<u8>,
    ) -> io::Result<Option<std::sync::Arc<lycoris_engine::animation_colour::ColourModelLayout>>>
    {
        Ok(Some(std::sync::Arc::new(
            lycoris_engine::animation_colour::ColourModelLayout { nodes: Vec::new() },
        )))
    }

    fn animation_binding_tracks(
        &mut self,
        _: ClipAddress,
    ) -> io::Result<Option<Vec<lycoris_engine::animation_colour::ColourControllerTrack>>> {
        let mut name = [0; 16];
        name[..7].copy_from_slice(b"MoveBox");
        Ok(Some(vec![
            lycoris_engine::animation_colour::ColourControllerTrack {
                name,
                name_hash: 0,
                lookup_name: false,
                channels: vec![lycoris_engine::animation_colour::ControllerChannel {
                    type_id: 1,
                    selector: 0,
                    axis: 0,
                    per_object_flag: 0,
                    parameter_kind: 0,
                    key_count: 1,
                    parameter: Vec::new(),
                }],
            },
        ]))
    }

    fn ez_motion(
        &mut self,
        _: DiskIndex,
        request: u8,
        _: u8,
        slots: &[Option<u32>],
    ) -> io::Result<Option<EzResolution>> {
        let motion = match request {
            31 => 2,
            _ => return Ok(None),
        };
        let Some(set) = slots.get(3).copied().flatten() else {
            return Ok(None);
        };
        Ok(Some(EzResolution {
            processor: EzProcessor::Battle,
            motion,
            group: 0,
            index: u32::from(motion),
            set,
            slot: 3,
        }))
    }

    fn field_motion_presence(
        &mut self,
        _: DiskIndex,
        set: u32,
        group: u8,
    ) -> io::Result<Option<u8>> {
        // This synthetic source contains the two finite walk-half clips 3 and 4,
        // without optional start/stop clips. Native transitions require this
        // authored presence mask before admitting either half.
        Ok((set == (BATTLE_SET & 0xffff) && group == 0).then_some(3))
    }

    fn clip_facts_at(
        &mut self,
        _: ClipAddress,
        _: f32,
        had_controller: bool,
    ) -> io::Result<Option<ResolvedClip>> {
        Ok(Some(crate::common::animation::resolved_clip(
            2.0,
            [0.0; 3],
            had_controller,
        )))
    }

    fn sample_pose(
        &mut self,
        _: PoseRequest<'_>,
        pose: &mut ActorPose,
    ) -> io::Result<Option<PoseOutcome>> {
        crate::common::animation::prepare_pose(pose)?;
        Ok(Some(crate::common::animation::finish_pose(
            pose, 0.0, false,
        )))
    }
}

#[test]
fn authored_command23_battle_request_enters_world_and_finishes_to_successor() -> io::Result<()> {
    let mut words = vec![0, 0];
    words.extend(crate::common::animation::create_with_set(
        1141, 0, BATTLE_SET,
    ));
    words.extend(command(0x22, 1, &[selector(1141, 0)]));
    // Command 23 slot byte zero selects Ez. The force flag uses row zero and omits
    // the default ten-frame lasting blend. Retail row zero/column two starts
    // motion 3; its finite finish successor is motion 4 in the same group.
    words.extend(command(0x23, 1, &[selector(1141, 0), 1, 31]));
    for _ in 0..18 {
        words.extend(command(0x0f, 0, &[]));
    }
    words.extend(command(0x00, 0, &[]));
    let mut options = crate::common::session_options();
    options.policy = PlaybackPolicy {
        hero_loaded_at_entry: false,
        ..PlaybackPolicy::default()
    };
    let mut session =
        PlaybackSession::start(prepared_usa(evd(&words)), Box::new(BattleAssets), options)?;
    let mut seen_start = false;
    let mut seen_successor = false;
    for _ in 0..18 {
        session.run()?;
        if let Some(actor) = session.world().actors.iter().next() {
            if actor.animation.motion_processor == Some(EzProcessor::Battle) {
                assert_eq!(actor.animation.motion_active_slot, 3);
                assert_eq!(
                    actor
                        .animation
                        .field_lasting
                        .as_ref()
                        .map(|row| row.resolution.motion),
                    Some(2)
                );
            }
            if actor.anim.running().is_some_and(|row| row.index == 3) {
                seen_start = true;
            }
            if seen_start && actor.anim.running().is_some_and(|row| row.index == 4) {
                seen_successor = true;
            }
        }
    }
    assert!(
        seen_start,
        "authored battle row zero/column two starts motion 3"
    );
    assert!(
        seen_successor,
        "finite motion 3 finishes into motion 4 through World::run_actors"
    );
    Ok(())
}
