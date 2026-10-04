use super::*;
use std::collections::{BTreeMap, BTreeSet};

fn actor(index: u16) -> ActorId {
    ActorId {
        index,
        generation: 1,
    }
}
fn facts() -> SpeakerFacts {
    SpeakerFacts {
        team: 0,
        attached: true,
        prohibit_mode: 0,
        action_status: 0,
        ailment: 0,
        hp_percent: 1.0,
        tactics_starting: true,
        fake_death: false,
        targeting_non_effect: 3,
        last_bustup_base_signal: 0.0,
    }
}
#[derive(Debug, PartialEq)]
enum Event {
    Exit,
    Start(ActorId, u16),
    Stop(usize),
    Portrait(ActorId, u8, f32),
    Erase(ActorId, f32),
}
struct Host {
    speakers: BTreeMap<ActorId, SpeakerFacts>,
    events: Vec<Event>,
    script_live: bool,
    start_fails: bool,
    forbidden: bool,
    portraits: BTreeSet<ActorId>,
    random: Vec<u32>,
    draws: Vec<u32>,
}
impl Default for Host {
    fn default() -> Self {
        Self {
            speakers: BTreeMap::from([(actor(0), facts()), (actor(1), facts())]),
            events: Vec::new(),
            script_live: true,
            start_fails: false,
            forbidden: false,
            portraits: BTreeSet::new(),
            random: Vec::new(),
            draws: Vec::new(),
        }
    }
}
impl ConversationHost for Host {
    fn speaker(&self, actor: ActorId) -> Option<SpeakerFacts> {
        self.speakers.get(&actor).copied()
    }
    fn team_zero_non_effect(&self) -> Vec<ActorId> {
        self.speakers
            .iter()
            .filter(|(_, f)| f.team == 0)
            .map(|(&a, _)| a)
            .collect()
    }
    fn random(&mut self, upper: u32) -> io::Result<u32> {
        self.draws.push(upper);
        Ok(if self.random.is_empty() {
            0
        } else {
            self.random.remove(0)
        })
    }
    fn forbidden_area(&self) -> io::Result<bool> {
        Ok(self.forbidden)
    }
    fn rmf_exit(&mut self) -> io::Result<()> {
        self.events.push(Event::Exit);
        Ok(())
    }
    fn start_script(&mut self, speaker: ActorId, id: u16) -> io::Result<Option<usize>> {
        self.events.push(Event::Start(speaker, id));
        Ok((!self.start_fails).then_some(3))
    }
    fn script_live(&self, _speaker: ActorId, _slot: usize) -> bool {
        self.script_live
    }
    fn stop_script(&mut self, slot: usize) -> io::Result<()> {
        self.events.push(Event::Stop(slot));
        Ok(())
    }
    fn display_portrait(&mut self, speaker: ActorId, flags: u8, fade: f32) -> io::Result<()> {
        self.events.push(Event::Portrait(speaker, flags, fade));
        self.portraits.insert(speaker);
        Ok(())
    }
    fn erase_portrait(&mut self, speaker: ActorId, fade: f32) -> io::Result<()> {
        self.events.push(Event::Erase(speaker, fade));
        if fade == 0.0 {
            self.portraits.remove(&speaker);
        }
        Ok(())
    }
    fn portrait_exists(&self, speaker: ActorId) -> bool {
        self.portraits.contains(&speaker)
    }
}
fn frame(sync: f32) -> ConversationFrame {
    ConversationFrame {
        sync,
        ..Default::default()
    }
}

#[test]
fn native_parameter_table_and_prohibit_modes_are_exact() -> io::Result<()> {
    assert_eq!(
        ConversationParam::for_id(0xe0),
        Some(ConversationParam {
            priority: 1,
            flags: 0x31,
            duration: 30
        })
    );
    assert_eq!(ConversationParam::for_id(30).unwrap().duration, u16::MAX);
    assert_eq!(ConversationParam::for_id(110).unwrap().priority, 7);
    assert!(ConversationParam::for_id(111).is_none());
    assert!(ConversationParam::for_id(31).is_none());
    let mut h = Host::default();
    let mut m = ConversationManager::default();
    h.speakers.get_mut(&actor(0)).unwrap().team = 1;
    assert_eq!(m.add_request(&mut h, actor(0), 0xc8)?, -1);
    h.speakers.get_mut(&actor(0)).unwrap().team = 0;
    h.speakers.get_mut(&actor(0)).unwrap().prohibit_mode = 2;
    assert_eq!(m.add_request(&mut h, actor(0), 0xc8)?, -1);
    assert_eq!(m.add_request(&mut h, actor(0), 0xc9)?, 0);
    assert_eq!(m.add_request(&mut h, actor(0), 300)?, 0);
    m.ending = true;
    assert_eq!(m.add_request(&mut h, actor(0), 301)?, -1);
    assert_eq!(
        (0..=10)
            .filter(|&a| !ailment_can_speak(a))
            .collect::<Vec<_>>(),
        [2, 3, 5]
    );
    Ok(())
}

#[test]
fn priority_is_ascending_and_equal_priority_duplicates_keep_arrival_order() -> io::Result<()> {
    let mut h = Host::default();
    let mut m = ConversationManager::default();
    for id in [0xd2, 0xcd, 0xc9, 0xc8] {
        assert_eq!(m.add_request(&mut h, actor(0), id)?, 0);
    }
    assert_eq!(
        m.requests.iter().map(|r| r.id).collect::<Vec<_>>(),
        [0xc8, 0xc9, 0xcd, 0xd2]
    );
    assert_eq!(m.add_request(&mut h, actor(0), 0xc8)?, -1);
    assert_eq!(m.add_request(&mut h, actor(0), 0xe1)?, 0);
    assert_eq!(m.add_request(&mut h, actor(0), 0xe1)?, 0);
    assert_eq!(m.requests.iter().filter(|r| r.id == 0xe1).count(), 2);
    Ok(())
}

#[test]
fn droppable_lines_use_showing_clock_and_waiting_priority_not_gap_timer() -> io::Result<()> {
    let mut h = Host::default();
    let mut m = ConversationManager::default();
    m.gap = 60.0;
    assert_eq!(m.add_request(&mut h, actor(0), 0xd0)?, 0);
    assert_eq!(m.add_request(&mut h, actor(1), 0xd5)?, -1);
    assert_eq!(m.add_request(&mut h, actor(1), 0xca)?, 0);
    assert_eq!(m.requests.iter().map(|r| r.id).collect::<Vec<_>>(), [0xca]);
    m.process(&mut h, frame(1.0))?;
    assert_eq!(m.add_request(&mut h, actor(1), 0xd0)?, -1);
    assert_eq!(m.requests[0].id, 0xca);
    Ok(())
}

#[test]
fn script_start_precedes_one_frame_portrait_and_real_script_exit_ends_the_line() -> io::Result<()> {
    let mut h = Host::default();
    let mut m = ConversationManager::default();
    h.speakers
        .get_mut(&actor(0))
        .unwrap()
        .last_bustup_base_signal = 1.0;
    m.add_request(&mut h, actor(0), 0xc9)?;
    m.process(&mut h, frame(1.0))?;
    assert_eq!(h.events, [Event::Exit, Event::Start(actor(0), 0xc9)]);
    assert_eq!(m.showing_time, 1.0);
    m.process(&mut h, frame(1.0))?;
    assert_eq!(h.events.last(), Some(&Event::Portrait(actor(0), 0xa1, 5.0)));
    h.script_live = false;
    m.process(&mut h, frame(1.0))?;
    assert!(m.requests.is_empty());
    assert_eq!(m.showing_time, -1.0);
    assert_eq!(m.gap, 59.0);
    assert_eq!(m.remembered_portrait, Some(actor(0)));
    assert!(!h.events.contains(&Event::Stop(3))); // vanished slot is cleared before FinishShow
    assert_eq!(
        &h.events[h.events.len() - 3..],
        [Event::Exit, Event::Exit, Event::Erase(actor(0), 5.0)]
    );
    m.delete_showing(&mut h, true)?;
    assert_eq!(m.remembered_portrait, None);
    Ok(())
}

#[test]
fn pauses_freeze_clocks_and_camp_deletes_only_the_showing_request() -> io::Result<()> {
    let mut h = Host::default();
    let mut m = ConversationManager::default();
    m.add_request(&mut h, actor(0), 0xc9)?;
    m.process(&mut h, frame(1.0))?;
    m.add_request(&mut h, actor(1), 0xd6)?;
    let before = m.clone();
    m.process(
        &mut h,
        ConversationFrame {
            paused: true,
            ..frame(30.0)
        },
    )?;
    assert_eq!(m, before);
    m.process(
        &mut h,
        ConversationFrame {
            camp_active: true,
            ..frame(1.0)
        },
    )?;
    assert_eq!(m.requests.len(), 1);
    assert_eq!(m.requests[0].id, 0xd6);
    assert_eq!(m.gap, 60.0);
    assert_eq!(m.showing_time, -1.0);
    assert!(h.events.contains(&Event::Stop(3)));
    Ok(())
}

#[test]
fn damage_interrupt_waits_sixty_units_and_fake_death_still_finishes() -> io::Result<()> {
    for fake in [false, true] {
        let mut h = Host::default();
        let mut m = ConversationManager::default();
        m.add_request(&mut h, actor(0), 0xc9)?;
        m.process(&mut h, frame(1.0))?;
        h.speakers.get_mut(&actor(0)).unwrap().action_status = 9;
        h.speakers.get_mut(&actor(0)).unwrap().fake_death = fake;
        m.showing_time = 59.0;
        m.process(&mut h, frame(1.0))?;
        assert_eq!(m.requests[0].id, 0xc9);
        m.process(&mut h, frame(1.0))?;
        if fake {
            assert!(m.requests.is_empty());
        } else {
            assert_eq!(m.requests[0].id, 0xe0);
            assert!(!m.requests[0].waiting);
        }
        assert!(h.events.contains(&Event::Stop(3)));
    }
    Ok(())
}

#[test]
fn showing_duration_is_strict_and_adjacent_tactics_caps_it_at_sixty() -> io::Result<()> {
    let mut h = Host::default();
    let mut m = ConversationManager::default();
    m.add_request(&mut h, actor(0), 0xc9)?;
    m.process(&mut h, frame(1.0))?;
    m.add_request(&mut h, actor(1), 300)?;
    m.showing_time = 60.0;
    m.process(&mut h, frame(0.0))?;
    assert_eq!(m.requests[0].id, 0xc9);
    m.showing_time = 60.01;
    m.process(&mut h, frame(0.0))?;
    assert_eq!(m.requests[0].id, 300);
    assert!(m.requests[0].waiting);
    assert_eq!(m.gap, FAST_GAP);
    m.process(&mut h, frame(1.0))?;
    assert!(!m.requests[0].waiting);
    h.speakers.get_mut(&actor(1)).unwrap().tactics_starting = false;
    m.process(&mut h, frame(1.0))?;
    assert!(m.requests.is_empty());
    Ok(())
}

#[test]
fn start_conditions_and_forbidden_area_preserve_non_droppable_retry() -> io::Result<()> {
    let mut h = Host::default();
    let mut m = ConversationManager::default();
    h.forbidden = true;
    m.add_request(&mut h, actor(0), 0xcd)?;
    m.process(&mut h, frame(1.0))?;
    assert!(m.requests[0].waiting);
    assert_eq!(m.gap, FAST_GAP);
    h.forbidden = false;
    m.process(&mut h, frame(1.0))?;
    assert!(m.requests.is_empty()); // HP recovered, StartShow fails then removes
    assert!(!h.events.iter().any(|e| matches!(e, Event::Start(..))));
    assert!(overlaps_forbidden_area([[-320.0, 80.0], [-320.0, 80.0]]));
    assert!(!overlaps_forbidden_area([[-106.0, 100.0], [-106.0, 160.0]]));
    Ok(())
}

#[test]
fn long_battle_is_once_and_idle_chatter_uses_strict_six_hundred_threshold() -> io::Result<()> {
    let mut h = Host::default();
    let mut m = ConversationManager::default();
    m.process(
        &mut h,
        ConversationFrame {
            battle_loop: true,
            battle_elapsed: 3600.0,
            ..frame(600.0)
        },
    )?;
    assert_eq!(h.draws, [2]);
    assert!(m.long_battle_requested);
    assert_eq!(m.chatter_time, 600.0);
    m.process(
        &mut h,
        ConversationFrame {
            battle_loop: true,
            battle_elapsed: 3601.0,
            ..frame(1.0)
        },
    )?;
    assert_eq!(h.draws, [2, 300, 2]);
    assert_eq!(m.chatter_time, 1.0);
    Ok(())
}

#[test]
fn failed_native_script_start_does_not_forge_a_live_slot_and_victory_is_source_selected()
-> io::Result<()> {
    let mut h = Host::default();
    let mut m = ConversationManager::default();
    h.start_fails = true;
    m.add_win_message(&mut h, actor(0), 3599.0)?;
    assert_eq!(m.requests[0].id, 0xdd);
    m.process(&mut h, frame(1.0))?;
    assert_eq!(m.requests[0].script_slot, None);
    assert!(!m.requests[0].waiting);
    m.process(&mut h, frame(1.0))?;
    assert!(m.showing().is_some());
    m.ending = true;
    assert_eq!(m.add_win_message(&mut h, actor(0), 3600.0)?, -1);
    m.ending = false;
    h.speakers.get_mut(&actor(0)).unwrap().ailment = 1;
    assert_eq!(m.add_win_message(&mut h, actor(0), 3600.0)?, 0);
    assert_eq!(m.requests[0].id, 0xdc);
    h.speakers.get_mut(&actor(0)).unwrap().ailment = 2;
    assert_eq!(m.add_win_message(&mut h, actor(0), 3600.0)?, -1);
    Ok(())
}
