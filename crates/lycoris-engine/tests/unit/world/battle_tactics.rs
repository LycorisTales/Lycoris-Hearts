use super::*;
use crate::checkpoint::WorldState;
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
fn live_analysis_window_halts_the_battle_loop_like_the_tactics_pause() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    assert!(!world.battle_tactics_window_doing());
    admitted_analysis(&mut world)?;
    assert!(world.battle_tactics_window_doing());
    world.battle_window_message(4, 2)?;
    assert!(!world.battle_tactics_window_doing());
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

/// Drives the real banter manager's AddRequest/Process into its showing
/// state; StartShow's script receipt names `slot`.
struct ShowingLine {
    slot: usize,
}
impl crate::combat::conversation::ConversationHost for ShowingLine {
    fn speaker(&self, _actor: ActorId) -> Option<crate::combat::conversation::SpeakerFacts> {
        Some(crate::combat::conversation::SpeakerFacts {
            team: 0,
            attached: true,
            prohibit_mode: 0,
            action_status: 0,
            ailment: 0,
            hp_percent: 1.0,
            tactics_starting: false,
            fake_death: false,
            targeting_non_effect: 0,
            last_bustup_base_signal: 0.0,
            current_hero: false,
        })
    }
    fn team_zero_non_effect(&self) -> Vec<ActorId> {
        Vec::new()
    }
    fn random(&mut self, _upper: u32) -> io::Result<u32> {
        Ok(0)
    }
    fn forbidden_area(&self) -> io::Result<bool> {
        Ok(false)
    }
    fn rmf_exit(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn start_script(&mut self, _speaker: ActorId, _id: u16) -> io::Result<Option<usize>> {
        Ok(Some(self.slot))
    }
    fn script_live(&self, _speaker: ActorId, _slot: usize) -> bool {
        true
    }
    fn stop_script(&mut self, _slot: usize) -> io::Result<()> {
        Ok(())
    }
    fn display_portrait(&mut self, _speaker: ActorId, _flags: u8, _fade: f32) -> io::Result<()> {
        Ok(())
    }
    fn erase_portrait(&mut self, _speaker: ActorId, _fade: f32) -> io::Result<()> {
        Ok(())
    }
    fn portrait_exists(&self, _speaker: ActorId) -> bool {
        false
    }
}

/// Analysis Ball (SE 0x7B) opens window 4 while a party line is showing.
/// winInit's SetPause(true) DeleteShowing(true) must stop that line's mode-13
/// script through the supplied owner, keep the waiting line, and open the
/// window; it used to fail with "battle conversation stop has no interpreter
/// owner" because the analysis path handed the manager no interpreter.
#[test]
fn analysis_start_finishes_the_showing_banter_line_through_the_script_owner() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut interpreter = Interpreter::new(
        crate::flags::EventFlags::from_words([0; 256]),
        crate::rng::EngineRandom::from_seed(17),
    );
    // The speaker's mode-13 conversation script, parked on a yielding NOP.
    let payload: Arc<[u8]> = [0x0144_5645u32, 0, 0, 0x0f, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>()
        .into();
    let slot = interpreter
        .set_prepared_script_number(
            &mut WorldHost {
                world: &mut world,
                assets: &mut NoAssets,
            },
            payload,
            13,
            0,
            2,
            0,
            0.0,
        )?
        .slot
        .ok_or_else(|| io::Error::other("conversation script was not installed"))?;
    let speaker = ActorId {
        index: 3,
        generation: 1,
    };
    let mut host = ShowingLine { slot };
    let mut manager = crate::combat::conversation::ConversationManager::default();
    assert_eq!(manager.add_request(&mut host, speaker, 0xc9)?, 0);
    manager.process(
        &mut host,
        crate::combat::conversation::ConversationFrame {
            sync: 1.0,
            ..Default::default()
        },
    )?;
    assert_eq!(manager.add_request(&mut host, speaker, 0xd2)?, 0);
    assert_eq!(
        manager.showing().and_then(|request| request.script_slot),
        Some(slot)
    );
    world.battle.conversation = manager;

    world.battle_window_message_with_scripts(&mut NoAssets, Some(&mut interpreter), 4, 1)?;

    assert!(world.battle.presentation.analysis.is_some());
    assert!(world.battle.conversation.showing().is_none());
    let remaining = world.battle.conversation.requests();
    assert_eq!(remaining.len(), 1);
    assert!(remaining[0].waiting);
    assert_eq!(remaining[0].id, 0xd2);
    assert_eq!(world.battle.conversation.gap, 60.0);
    assert!(!interpreter.slot(slot).is_some_and(|state| state.live()));
    Ok(())
}
