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
        current_hero: false,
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
fn a_shown_low_hp_line_leaving_the_list_empty_asks_a_healthy_teammate() -> io::Result<()> {
    // ~CBtlConversationRequest USA 0x3BD530: a 0xCD line that showed, with
    // the list now empty, draws one team-0 non-effect teammate other than
    // the speaker whose HP rate is not below one half (0x3BD5E0..0x3BD64C).
    let mut h = Host::default();
    h.speakers.get_mut(&actor(0)).unwrap().hp_percent = 0.1;
    let mut hurt = facts();
    hurt.hp_percent = 0.49;
    h.speakers.insert(actor(2), hurt);
    let mut m = ConversationManager::default();
    m.add_request(&mut h, actor(0), 0xcd)?;
    m.process(&mut h, frame(1.0))?;
    assert!(m.showing().is_some_and(|request| request.id == 0xcd));
    m.delete_showing(&mut h, false)?;
    assert_eq!(h.draws, [1]);
    assert_eq!(
        m.requests
            .iter()
            .map(|r| (r.speaker, r.id, r.waiting))
            .collect::<Vec<_>>(),
        [(actor(1), 0xde, true)]
    );
    assert_eq!(m.gap, 60.0);

    // Another queued line keeps the list non-empty: no reply, no draw.
    let mut h = Host::default();
    h.speakers.get_mut(&actor(0)).unwrap().hp_percent = 0.1;
    let mut m = ConversationManager::default();
    m.add_request(&mut h, actor(0), 0xcd)?;
    m.process(&mut h, frame(1.0))?;
    m.add_request(&mut h, actor(1), 0xd2)?;
    m.delete_showing(&mut h, false)?;
    assert!(h.draws.is_empty());
    assert_eq!(m.requests.iter().map(|r| r.id).collect::<Vec<_>>(), [0xd2]);
    // A line that never showed (+0x21 still set) asks for nothing either.
    m.add_request(&mut h, actor(0), 0xcd)?;
    m.delete_waiting(&mut h, actor(0), 0xcd)?;
    m.delete_waiting(&mut h, actor(1), 0xd2)?;
    assert!(m.requests.is_empty());
    assert!(h.draws.is_empty());
    Ok(())
}

#[test]
fn a_shown_c8_line_queues_df_unless_the_current_hero_spoke_it() -> io::Result<()> {
    for (hero, expected) in [(false, vec![(actor(1), 0xdfu16)]), (true, vec![])] {
        let mut h = Host::default();
        h.speakers.get_mut(&actor(0)).unwrap().current_hero = hero;
        let mut m = ConversationManager::default();
        m.add_request(&mut h, actor(0), 0xc8)?;
        m.process(&mut h, frame(1.0))?;
        assert!(m.showing().is_some_and(|request| request.id == 0xc8));
        // DeleteAllRequest (0x3BDB10..0x3BDB30) saved the list sentinel as
        // the next node, so the last destructor's reply survives the walk.
        m.delete_all(&mut h)?;
        assert_eq!(
            m.requests
                .iter()
                .map(|r| (r.speaker, r.id))
                .collect::<Vec<_>>(),
            expected,
            "hero {hero}"
        );
        assert_eq!(m.showing_time, -1.0);
        assert_eq!(m.gap, 60.0);
    }
    Ok(())
}

#[test]
fn idle_chatter_clock_accumulates_with_the_truncating_ee_add() -> io::Result<()> {
    // Process 3BE458 `add.s`: 1.0 + 0.75 ulp stays 1.0 on the console, where
    // IEEE rounding would reach the next float.
    let mut h = Host::default();
    let mut m = ConversationManager {
        chatter_time: 1.0,
        ..ConversationManager::default()
    };
    m.process(
        &mut h,
        ConversationFrame {
            battle_loop: true,
            ..frame(f32::from_bits(0x33c0_0000))
        },
    )?;
    assert_eq!(m.chatter_time.to_bits(), 1.0f32.to_bits());
    Ok(())
}
