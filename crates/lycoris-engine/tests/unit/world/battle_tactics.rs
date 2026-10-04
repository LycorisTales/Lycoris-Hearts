use super::*;
use crate::checkpoint::WorldState;
use crate::world::camp_window_status::CampWindowStatus;
use lycoris_core::GameBuild;
use lycoris_formats::paf::{Paf, Primitive, Sequence};
use std::collections::BTreeMap;

struct Panels;
impl TacticsPresentationHost for Panels {
    fn wide(&self) -> bool {
        false
    }
    fn paf(&mut self, member: u16) -> io::Result<Arc<Paf>> {
        if matches!(member, 0x44 | 0x1a | 0xd6) {
            return Ok(Arc::new(
                Sequence {
                    clock: 0.0,
                    offset: [0; 2],
                    primitives: (0..36)
                        .map(|index| Primitive {
                            position: Some([index * 4, 0]),
                            size: Some([100, 16]),
                            depth: Some(940),
                            ..Default::default()
                        })
                        .collect(),
                    scratch_records: 0,
                }
                .snapshot(),
            ));
        }
        Ok(Arc::new(Paf {
            offset: 0,
            attribute: 0,
            unknown: 0,
            duration: 12,
            primitive_count: 36,
            last_block_words: 0,
            blocks: Vec::new(),
            end: 0,
        }))
    }
    fn paf_offset(&mut self, _member: u16) -> io::Result<i16> {
        Ok(0)
    }
    fn execute(&mut self, _command: TacticsWindowCommand) -> io::Result<()> {
        panic!("lifecycle fixtures admit their pause through the World bridge")
    }
}

fn admitted_tactics(world: &mut World) -> io::Result<()> {
    world.battle_window_message(0x15, 1)?;
    let mut descriptors = vec![0; 0x118];
    for (index, mask) in [0x10u32, 0x20, 0x40, 0x80].into_iter().enumerate() {
        descriptors[0x108 + index * 4..0x10c + index * 4].copy_from_slice(&mask.to_le_bytes());
    }
    let mut facts = TacticsWindowFacts {
        hero_character: 1,
        ..Default::default()
    };
    facts.party[0] = Some(TacticsCharacterRow {
        character: 2,
        actor: Some(ActorId {
            index: 1,
            generation: 1,
        }),
        hp: 80,
        previous_hp: 75,
        hp_max: 100,
        enabled: true,
        ..Default::default()
    });
    let manager = world.battle.presentation.tactics.as_mut().unwrap();
    manager.admit_descriptors(Arc::from(descriptors))?;
    manager.frame_in(&facts, 1.0, &mut Panels)?;
    world.set_battle_tactics_pause(true, 1)?;
    Ok(())
}

fn admitted_analysis(world: &mut World) -> io::Result<AnalysisDataFrame> {
    world.battle_window_message(4, 1)?;
    let facts = AnalysisDataFrame {
        row: TacticsCharacterRow {
            character: 1001,
            instance: 2,
            actor: Some(ActorId {
                index: 7,
                generation: 1,
            }),
            hp: 17,
            hp_max: 50,
            ..Default::default()
        },
        level: 6,
        hidden_hp: true,
        defence_element: 3,
        special_effects: 0x2000,
    };
    let manager = world.battle.presentation.analysis.as_mut().unwrap();
    manager.admit(Arc::from(vec![0; 0x10a8]), BTreeMap::new())?;
    manager.frame_in(Some(facts), 1.0, &mut Panels)?;
    Ok(facts)
}

#[test]
fn tactics_pause_restores_clock_and_native_mask_without_touching_new_mask_bits() {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.map.world_clock.enabled = true;
    world.map.animation.set_halt(4, 0xff);
    world.application.flags_176 |= 0x20;
    world.set_battle_tactics_pause(true, 1).unwrap();
    assert!(!world.map.world_clock.enabled);
    assert_eq!(world.map.animation.halt_byte(), 12);
    assert_eq!(world.application.battle_tactics_pause_byte, 1);
    world.map.animation.set_halt(2, 2);
    world.set_battle_tactics_pause(false, 1).unwrap();
    assert!(world.map.world_clock.enabled);
    assert_eq!(world.map.animation.halt_byte(), 6);
    assert_eq!(world.application.battle_tactics_pause_byte, 0);
    assert_ne!(world.application.flags_176 & 0x20, 0);
}
#[test]
fn repeated_pause_keeps_first_environment_and_delete_releases_it() {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.battle_tactics_window_message(1).unwrap();
    world.map.world_clock.enabled = true;
    world.set_battle_tactics_pause(true, 1).unwrap();
    let saved = world.battle.presentation.tactics_pause.clone();
    world.set_battle_tactics_pause(true, 3).unwrap();
    assert_eq!(world.battle.presentation.tactics_pause, saved);
    world.battle_tactics_window_message(2).unwrap();
    assert!(world.map.world_clock.enabled);
    assert!(world.battle.presentation.tactics.is_none());
    assert!(world.battle.presentation.tactics_pause.is_none());
    assert_eq!(world.battle.presentation.tactics_result, -1);
}
#[test]
fn lifecycle_status_uses_show_stop_and_pending_frame_bits() {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    assert_eq!(world.battle_tactics_window_message(13).unwrap(), -1);
    world.battle_tactics_window_message(1).unwrap();
    world.battle_tactics_window_message(3).unwrap();
    world.battle_tactics_window_message(8).unwrap();
    world.battle_tactics_window_message(11).unwrap();
    assert_eq!(world.battle_tactics_window_message(13).unwrap(), 7);
    world.battle_tactics_window_message(9).unwrap();
    world.battle_tactics_window_message(4).unwrap();
    assert_eq!(world.battle_tactics_window_message(13).unwrap(), 4);
}

#[test]
fn native_menu_constructors_are_shown_before_frame_in_and_start_preserves_existing_status()
-> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.map.world_clock.enabled = true;
    for id in [0x15, 4] {
        world.battle_window_message(id, 1)?;
        assert_eq!(world.battle_window_message(id, 13)?, 1);
        assert!(world.battle_tactics_frames().is_empty());
        assert!(world.battle_tactics_menu_frames().is_empty());
        let saved = world.battle.presentation.analysis_pause.clone();
        world.battle_window_message(id, 4)?;
        world.battle_window_message(id, 8)?;
        world.battle_window_message(id, 1)?;
        assert_eq!(world.battle_window_message(id, 13)?, 2);
        assert_eq!(world.battle.presentation.analysis_pause, saved);
        world.battle_window_message(id, 2)?;
        assert!(world.messages.open_windows.is_empty());
        assert!(world.map.world_clock.enabled);
    }
    Ok(())
}

#[test]
fn camp_status_roundtrip_restores_dedicated_menu_visibility_and_stop_without_recreating_children()
-> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    admitted_tactics(&mut world)?;
    admitted_analysis(&mut world)?;
    world.battle_window_message(0x15, 8)?;
    assert_eq!(world.messages.open_windows, [0x15, 4]);
    assert_eq!(world.battle_window_message(0x15, 13)? & 3, 3);
    assert_eq!(world.battle_window_message(4, 13)? & 3, 1);
    let shown = world.battle_tactics_menu_frames();
    assert!(!shown.is_empty());
    let saved = CampWindowStatus::push(&mut world)?;
    assert_eq!(world.battle_window_message(0x15, 13)? & 3, 3);
    assert_eq!(world.battle_window_message(4, 13)? & 3, 3);
    let checkpoint = WorldState::capture(&world);
    for _ in 0..2 {
        world.battle_window_message(0x15, 4)?;
        world.battle_window_message(4, 4)?;
        assert!(world.battle_tactics_menu_frames().is_empty());
        saved.clone().restore(&mut world)?;
        assert_eq!(world.battle_window_message(0x15, 13)? & 3, 3);
        assert_eq!(world.battle_window_message(4, 13)? & 3, 1);
        assert_eq!(world.battle_tactics_menu_frames(), shown);
        checkpoint.restore(&mut world)?;
    }
    world.battle_window_message(4, 2)?;
    saved.restore(&mut world)?;
    assert!(world.battle.presentation.analysis.is_none());
    assert!(!world.messages.open_windows.contains(&4));
    assert!(world.battle.presentation.tactics.is_some());
    Ok(())
}

#[test]
fn battle_frame_publishes_each_active_and_exiting_menu_primitive_once_after_checkpoint_replay()
-> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    admitted_tactics(&mut world)?;
    admitted_analysis(&mut world)?;
    for exiting in [false, true] {
        if exiting {
            world.battle_window_message(0x15, 12)?;
            world.battle_window_message(4, 12)?;
        }
        let checkpoint = WorldState::capture(&world);
        for _ in 0..2 {
            let expected = world.battle_tactics_frames();
            assert!(!expected.is_empty());
            let frame = world.battle_window_frame().unwrap();
            assert_eq!(frame.primitives.len(), expected.len());
            for (published, owned) in frame.primitives.iter().zip(&expected) {
                assert_eq!(published.pose, owned.pose);
                assert_eq!(published.visible, owned.visible);
            }
            checkpoint.restore(&mut world)?;
        }
    }
    world.battle_window_message(0x15, 2)?;
    world.battle_window_message(4, 2)?;
    assert!(world.battle_window_frame().is_none());
    Ok(())
}

#[test]
fn tactics_frame_out_keeps_manager_children_until_body_deletion_and_end_destroys_them()
-> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.map.world_clock.enabled = true;
    admitted_tactics(&mut world)?;
    assert!(!world.map.world_clock.enabled);
    world.battle_tactics_window_message(12)?;
    assert!(world.map.world_clock.enabled);
    assert!(world.battle.presentation.tactics.is_some());
    assert!(world.battle.presentation.tactics_pause.is_none());
    assert_eq!(world.battle_tactics_window_message(5)?, -1);
    let frozen = world.battle_tactics_menu_frames();
    assert_eq!(frozen.len(), 1);
    assert_eq!(frozen[0].panel, TacticsPanel::Party);
    assert!(matches!(
        frozen[0].rows[0],
        TacticsRow::Character(TacticsCharacterRow {
            character: 2,
            hp: 80,
            ..
        })
    ));
    assert!(
        world
            .battle
            .presentation
            .tactics
            .as_ref()
            .unwrap()
            .retained_bytes()
            > 0
    );
    let saved = WorldState::capture(&world);
    let mut outcomes = Vec::new();
    for _ in 0..2 {
        saved.restore(&mut world)?;
        assert_eq!(world.battle_tactics_menu_frames(), frozen);
        for _ in 0..20 {
            world.battle.presentation.run_primitives(1.0)?;
        }
        assert!(
            !world.battle_tactics_menu_frames().is_empty(),
            "global primitive completion alone does not run child deletion"
        );
        world.battle.presentation.tactics.as_mut().unwrap().run(
            &TacticsWindowFacts::default(),
            0,
            0,
            1.0,
            &mut Panels,
        )?;
        assert!(world.battle_tactics_menu_frames().is_empty());
        assert!(world.battle.presentation.tactics.is_some());
        assert!(world.map.world_clock.enabled);
        world.battle_tactics_window_message(2)?;
        assert!(world.battle.presentation.tactics.is_none());
        outcomes.push(world.seeded_digest("tactics-frameout-children".into()));
    }
    assert_eq!(outcomes[0], outcomes[1]);
    saved.restore(&mut world)?;
    world.battle_tactics_window_message(2)?;
    assert!(world.battle.presentation.tactics.is_none());
    assert!(world.battle_tactics_menu_frames().is_empty());
    assert!(world.battle_tactics_frames().is_empty());
    world.battle_tactics_window_message(1)?;
    assert!(world.battle_tactics_menu_frames().is_empty());
    Ok(())
}

#[test]
fn analysis_frame_out_preserves_data_exit_but_end_destroys_all_linked_children() -> io::Result<()> {
    for message in [2, 12] {
        let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
        world.map.world_clock.enabled = true;
        world.battle_window_message(8, 1)?;
        world.battle_window_message(8, 3)?;
        world.battle_window_message(8, 8)?;
        assert_eq!(world.battle_window_message(8, 13)? & 3, 3);
        let facts = admitted_analysis(&mut world)?;
        assert!(!world.map.world_clock.enabled);
        assert_eq!(world.battle_window_message(8, 13)? & 3, 1);
        world.battle_analysis_window_message(message)?;
        assert!(world.map.world_clock.enabled);
        assert_eq!(world.battle_window_message(8, 13)? & 3, 3);
        assert!(world.battle.presentation.analysis_pause.is_none());
        assert_eq!(world.battle.presentation.analysis_result, -1);
        if message == 12 {
            assert!(world.battle.presentation.analysis.as_ref().unwrap().shown);
            let frames = world.battle_tactics_menu_frames();
            assert_eq!(frames.len(), 1);
            assert_eq!(frames[0].panel, TacticsPanel::Analysis);
            assert_eq!(frames[0].analysis, Some(facts));
            assert!(
                world
                    .battle_tactics_frames()
                    .iter()
                    .all(|frame| frame.visible)
            );
            let saved = WorldState::capture(&world);
            for _ in 0..20 {
                world.battle.presentation.run_primitives(1.0)?;
            }
            assert!(!world.battle_tactics_menu_frames().is_empty());
            world
                .battle
                .presentation
                .analysis
                .as_mut()
                .unwrap()
                .run(None, 0, 1.0, &mut Panels)?;
            assert!(world.battle_tactics_menu_frames().is_empty());
            saved.restore(&mut world)?;
            assert_eq!(world.battle_tactics_menu_frames(), frames);
            world.battle_analysis_window_message(2)?;
        }
        assert!(world.battle.presentation.analysis.is_none());
        assert!(world.battle_tactics_frames().is_empty());
        assert!(world.battle_tactics_menu_frames().is_empty());
    }
    Ok(())
}
